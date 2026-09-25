use anyhow::Result;
use std::collections::BTreeMap;
use std::io;
use std::string::String;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::time::{Duration, sleep};
use zbus::{Connection, connection, interface, object_server::SignalEmitter};

use crate::adopt::{Context, Managed, Port, classify_port, clear_state_env, set_mode_adopted};
use crate::configfs::{ConfigFs, SysConfigFs};
use crate::configuration::Configuration;
use crate::gadget::discover_gadgets;
use crate::plan::adopted_mode;
use crate::policy::{GadgetClass, check_host_mode, check_replaceable};
use crate::service::{ModeServices, SystemServices};
use crate::sysfs::sysfs_read;
use crate::sysroot::SysRoot;
use crate::udc::{UDC, UDCMode, discover_udcs};
use crate::urs::URSRole;
use crate::urs::{URS, discover_urss};
use crate::utils::{string_to_udcmode, udcmode_to_string};
use crate::window::{WindowThread, lock_memory};

/*
 * State shared by every mode switch. Holding the daemon lock grants it, so
 * D-Bus calls, the default mode at startup and the SIGTERM cleanup never
 * change gadgets concurrently.
 */
pub struct Core {
    config: Arc<Configuration>,
    sys: SysRoot,
    cfs: Arc<dyn ConfigFs>,
    services: Arc<dyn ModeServices>,
    /* Spawned at startup, before memory is locked */
    window: WindowThread,
    lock_memory: fn() -> io::Result<()>,
    memory_locked: bool,
    /* Adopted gadgets by UDC */
    adopted: BTreeMap<String, Managed>,
}

pub struct Daemon {
    pub core: Mutex<Core>,
}

impl Daemon {
    pub fn new(config: Arc<Configuration>, sys: SysRoot) -> io::Result<Arc<Self>> {
        let cfs = Arc::new(SysConfigFs::new(sys.clone()));
        return Self::with_parts(config, sys, cfs, Arc::new(SystemServices), lock_memory);
    }

    pub fn with_parts(
        config: Arc<Configuration>,
        sys: SysRoot,
        cfs: Arc<dyn ConfigFs>,
        services: Arc<dyn ModeServices>,
        lock_memory: fn() -> io::Result<()>,
    ) -> io::Result<Arc<Self>> {
        return Ok(Arc::new(Self {
            core: Mutex::new(Core {
                config,
                sys,
                cfs,
                services,
                window: WindowThread::spawn()?,
                lock_memory,
                memory_locked: false,
                adopted: BTreeMap::new(),
            }),
        }));
    }
}

pub struct UsbModedDBus {
    daemon: Arc<Daemon>,
}

impl UsbModedDBus {
    pub fn new(daemon: Arc<Daemon>) -> Self {
        return Self { daemon };
    }

    /*
     * Cleanup on SIGTERM. Waits for a mode switch in progress to finish,
     * then falls back to charging_only.
     */
    pub async fn shutdown(&self, emitter: SignalEmitter<'_>) -> Result<(), zbus::fdo::Error> {
        let mut core = self.daemon.core.lock().await;
        return core.shutdown(Some(&emitter)).await;
    }
}

async fn show_dialog(emitter: Option<&SignalEmitter<'_>>) {
    let Some(emitter) = emitter else {
        return;
    };
    if let Err(error) = emitter
        .sig_usb_event_ind(String::from("mode_requested_show_dialog"))
        .await
    {
        eprintln!("❌ Failed to emit signal to show dialog: {error}");
    }
}

impl Core {
    /*
     * Fall back to charging_only, unless a gadget that usb-signaller must not
     * replace holds a UDC. That gadget, for example one serving the root
     * filesystem, stays untouched: no configfs write.
     */
    pub async fn shutdown(
        &mut self,
        emitter: Option<&SignalEmitter<'_>>,
    ) -> Result<(), zbus::fdo::Error> {
        /* Adopted, also while its UDC is away: the next instance adopts it again */
        self.forget_departed();
        if let Some(managed) = self.adopted.values().next() {
            println!(
                "ℹ️  Leaving adopted gadget {} on UDC {} untouched",
                managed.gadget, managed.udc
            );
            return Ok(());
        }
        for (udc, gadget) in UDC::bound_gadgets(&self.sys) {
            let class = GadgetClass::classify(&self.config, &gadget);
            if class.is_protected() {
                println!(
                    "ℹ️  Leaving {} gadget {gadget} on UDC {udc} untouched",
                    class.describe()
                );
                return Ok(());
            }
        }
        if let Err(err) = self.check_waiting_gadgets() {
            println!("ℹ️  Leaving it untouched: {err}");
            return Ok(());
        }

        self.set_mode("charging_only", emitter).await?;
        return Ok(());
    }

    /*
     * A gadget usb-signaller must not replace can keep its UDC name while
     * it is not bound: its UDC went away, for example during a host role
     * excursion, and the kernel binds the gadget again when the UDC
     * returns. Neither replace it nor write a USB role, which would bring
     * the UDC back, while such a gadget waits.
     */
    fn check_waiting_gadgets(&self) -> anyhow::Result<()> {
        let bound = UDC::bound_gadgets(&self.sys);
        for gadget in discover_gadgets(&self.sys) {
            if bound.iter().any(|(_, g)| *g == gadget) {
                continue;
            }
            let class = GadgetClass::classify(&self.config, &gadget);
            if !class.is_protected() {
                continue;
            }
            if let Ok(udc) = self.cfs.read_udc(&gadget)
                && !udc.is_empty()
            {
                return Err(anyhow::anyhow!(
                    "{} gadget {gadget} waits for UDC {udc} to return; not replacing it",
                    class.describe()
                ));
            }
        }
        return Ok(());
    }

    /*
     * Forget adopted gadgets that no longer hold their UDC. A gadget whose
     * UDC is away (host role) keeps the UDC name, and the kernel binds it
     * again when the UDC returns: it stays adopted, and protected.
     */
    fn forget_departed(&mut self) {
        let udcs = discover_udcs(&self.sys);
        let sys = &self.sys;
        let cfs = &*self.cfs;
        self.adopted.retain(|udc, managed| {
            let bound = udcs.contains(udc)
                && UDC::bound_gadget_name(sys, udc).as_deref() == Some(managed.gadget.as_str());
            let waiting = !bound && cfs.read_udc(&managed.gadget).is_ok_and(|name| name == *udc);
            if waiting {
                println!(
                    "ℹ️  Adopted gadget {} waits for UDC {udc} to return",
                    managed.gadget
                );
            } else if !bound {
                println!(
                    "ℹ️  Gadget {} no longer holds UDC {udc}: no longer adopted",
                    managed.gadget
                );
            }
            bound || waiting
        });
    }

    /*
     * Lock all memory once, for the rest of the process's life, before the
     * first gadget is adopted. Without the lock, adopting is unsafe.
     */
    fn ensure_memory_locked(&mut self) -> bool {
        if self.memory_locked {
            return true;
        }
        if let Err(err) = (self.lock_memory)() {
            eprintln!("⚠️  mlockall failed: {err}; refusing to adopt");
            return false;
        }
        self.memory_locked = true;
        /*
         * VmLck counts every locked mapping, also address space that is only
         * reserved, such as malloc arenas; VmRSS is what is resident.
         */
        if let Ok(status) = sysfs_read(self.sys.proc.join("self/status")) {
            let field = |name: &str| {
                return status
                    .lines()
                    .find_map(|line| line.strip_prefix(name))
                    .map(|value| value.trim().to_string());
            };
            if let Some(locked) = field("VmLck:") {
                println!(
                    "ℹ️  Memory locked for adopted gadgets: VmLck {locked} (mapped), VmRSS {} (resident)",
                    field("VmRSS:").unwrap_or_else(|| "unknown".to_string())
                );
            }
        }
        return true;
    }

    /*
     * Classify what holds every UDC, adopting declared gadgets that ask for
     * it and pass validation. Adoption performs no bus operation. Gadgets
     * adopted before stay adopted while they hold the same UDC.
     */
    pub fn refresh_adoption(&mut self) {
        self.forget_departed();

        for udc in discover_udcs(&self.sys) {
            if self.adopted.contains_key(&udc) {
                continue;
            }
            let bound = UDC::bound_gadget_name(&self.sys, &udc);
            let port = classify_port(&self.config, &*self.cfs, &self.sys, &udc, bound.as_deref());
            if let Port::Adopted(managed) = port {
                if !self.ensure_memory_locked() {
                    eprintln!(
                        "❌ Not adopting {}: memory could not be locked; it stays protected",
                        managed.gadget
                    );
                    continue;
                }
                println!(
                    "ℹ️  Adopted gadget {} on UDC {udc} ({}), pins {}, mode {}",
                    managed.gadget,
                    managed.config,
                    managed
                        .pins
                        .iter()
                        .cloned()
                        .collect::<Vec<String>>()
                        .join(", "),
                    udcmode_to_string(managed.mode.clone())
                );
                self.adopted.insert(udc, managed);
            }
        }
    }

    /* Mode to report for a UDC: an adopted gadget's mode, else the one read from the UDC */
    fn reported_mode(&self, udc: &UDC) -> UDCMode {
        if let Some(managed) = self.adopted.get(&udc.name)
            && udc.bound_gadget.as_deref() == Some(managed.gadget.as_str())
        {
            return managed.mode.clone();
        }
        return udc.mode.clone();
    }

    /* Modes offered to users */
    fn available_modes(&self) -> String {
        /* An adopted gadget supports fewer modes so far, and never host role */
        if let Some(managed) = self.adopted.values().next() {
            return ["developer_mode", "tethering_mode", "charging_only"]
                .into_iter()
                .filter(|mode| {
                    managed
                        .allowed_modes
                        .as_ref()
                        .is_none_or(|allowed| allowed.contains(*mode))
                })
                .collect::<Vec<&str>>()
                .join(",");
        }

        /*
         * Netboot mode is never available for users.
         * Unknown and disconnected modes are internal modes.
         */
        let mut available_modes =
            String::from("developer_mode,tethering_mode,charging_only,mtp_ffs_mode");

        /*
         * USB Role Switcher is required for host mode, which is not offered
         * while set_mode would refuse it.
         */
        let host_mode_refused =
            check_host_mode(&self.config, &UDC::bound_gadgets(&self.sys)).is_err();
        for name in &discover_urss(&self.sys) {
            if !host_mode_refused && URS::load(&self.sys, name).is_ok() {
                available_modes.push_str(",host_mode");
                break;
            }
        }

        return available_modes;
    }

    /* A mode switch on an adopted gadget; no USB role is written (bound means device role) */
    async fn set_mode_on_adopted(
        &mut self,
        udc: &str,
        mode: &str,
        emitter: Option<&SignalEmitter<'_>>,
    ) -> Result<String, zbus::fdo::Error> {
        let Some(managed) = self.adopted.get_mut(udc) else {
            return Err(zbus::fdo::Error::Failed(format!(
                "UDC {udc} holds no adopted gadget"
            )));
        };
        /* The kernel binds it again when its UDC returns; a switch now could only fail */
        if !discover_udcs(&self.sys).iter().any(|name| name == udc)
            || UDC::bound_gadget_name(&self.sys, udc).as_deref() != Some(managed.gadget.as_str())
        {
            let message = format!(
                "adopted gadget {} waits for UDC {udc} to return; not switching modes",
                managed.gadget
            );
            eprintln!("❌ {message}");
            return Err(zbus::fdo::Error::Failed(message));
        }
        let ctx = Context {
            sys: &self.sys,
            cfs: &*self.cfs,
            services: &*self.services,
            window: &self.window,
        };
        match set_mode_adopted(&ctx, managed, mode).await {
            Ok(new_mode) => {
                println!(
                    "ℹ️  Adopted gadget {} on UDC {udc} is in {}",
                    managed.gadget,
                    udcmode_to_string(new_mode.clone())
                );
                show_dialog(emitter).await;
                return Ok(udcmode_to_string(new_mode).to_string());
            }
            Err(err) => {
                eprintln!("❌ {err:#}");
                return Err(zbus::fdo::Error::Failed(format!("{err:#}")));
            }
        }
    }

    pub async fn set_mode(
        &mut self,
        mode: &str,
        emitter: Option<&SignalEmitter<'_>>,
    ) -> Result<String, zbus::fdo::Error> {
        println!("ℹ️  DBus: set_mode({mode})");

        /* Netboot mode may never be interrupted */
        if mode == "netboot_mode" {
            eprintln!("⚠️  Netboot mode cannot be changed");
            return Err(zbus::fdo::Error::Failed(
                "Netboot mode cannot be changed".into(),
            ));
        }

        /*
         * An adopted gadget is switched in place, before any USB role is
         * written: host role would remove the UDC it is bound to.
         */
        self.refresh_adoption();
        if let Some(udc) = self.adopted.keys().next().cloned() {
            if adopted_mode(mode).is_none() {
                let gadget = &self.adopted[&udc].gadget;
                eprintln!("❌ {mode} is not supported while gadget {gadget} is adopted");
                return Err(zbus::fdo::Error::Failed(format!(
                    "{mode} is not supported while gadget {gadget} is adopted"
                )));
            }
            return self.set_mode_on_adopted(&udc, mode, emitter).await;
        }

        /*
         * Gadgets usb-signaller must not replace are checked before any USB
         * role is written: host role removes the UDC, which unbinds them.
         */
        let bound = UDC::bound_gadgets(&self.sys);
        if mode == "host_mode" {
            if let Err(err) = check_host_mode(&self.config, &bound) {
                eprintln!("❌ {err}");
                return Err(zbus::fdo::Error::Failed(format!("{err}")));
            }
        } else {
            for (udc, gadget) in &bound {
                if let Err(err) = check_replaceable(&self.config, udc, gadget) {
                    eprintln!("❌ {err}");
                    return Err(zbus::fdo::Error::Failed(format!("{err}")));
                }
            }
            if let Err(err) = self.check_waiting_gadgets() {
                eprintln!("❌ {err}");
                return Err(zbus::fdo::Error::Failed(format!("{err}")));
            }
        }

        /*
         * The mode scripts find usb-signaller's own gadgets themselves:
         * remove an adopted gadget's state file before any of their
         * services can start.
         */
        clear_state_env(&self.sys);

        /* USB Role Switcher */
        for name in &discover_urss(&self.sys) {
            if URS::load(&self.sys, name).is_ok() {
                let role = match mode {
                    "host_mode" => URSRole::Host,
                    _ => URSRole::Device,
                };

                /* Configure role */
                match URS::set_role(&self.sys, &role) {
                    Ok(urs) => {
                        println!("URS reconfigured:");
                        println!("  Name: {}", urs.name);
                        println!("  Role: {:?}", urs.role);
                        if let Some(udc) = urs.udc {
                            println!("  UDC: {}", udc.name);
                        }
                    }
                    /* Host mode is only reached through the role switch */
                    Err(err) if role == URSRole::Host => {
                        eprintln!("❌ Switching to host role failed: {err:?}");
                        return Err(zbus::fdo::Error::Failed(format!(
                            "Switching to host role failed: {err:?}"
                        )));
                    }
                    Err(err) => {
                        eprintln!("⚠️  Switching to device role failed: {err:?}");
                    }
                }

                /* Host role doesn't require any UDC configuration, return here */
                if role == URSRole::Host {
                    /* Trigger show dialog */
                    show_dialog(emitter).await;
                    return Ok("host_mode".to_string());
                }
            }
        }

        /* Role is device, process UDC */
        /* Determine the target mode enum before moving 'mode' */
        let target_mode = string_to_udcmode(mode);

        /* Apply the mode to discovered UDCs */
        for name in &discover_udcs(&self.sys) {
            match UDC::load(&self.sys, name) {
                Ok(udc) => {
                    match UDC::set_mode(&self.sys, udc, target_mode.clone(), &self.config) {
                        Ok(udc) => {
                            println!("UDC reconfigured:");
                            println!("  Name: {}", udc.name);
                            println!("  Enabled: {}", udc.enabled);
                            println!("  Mode: {:?}", udc.mode);
                            if let Some(gadget) = udc.gadget {
                                println!("  Gadget: {}", gadget.name);
                            }
                            let return_str = udcmode_to_string(target_mode);

                            /* Trigger show dialog */
                            show_dialog(emitter).await;

                            return Ok(return_str.to_string());
                        }
                        Err(err) => {
                            eprintln!("❌ UDC reconfiguring failed: {err:?}");
                            return Err(zbus::fdo::Error::Failed(format!(
                                "UDC reconfiguring failed: {err:?}"
                            )));
                        }
                    };
                }
                Err(err) => {
                    eprintln!("❌ UDC loading failed: {err:?}");
                    return Err(zbus::fdo::Error::Failed(format!(
                        "UDC loading failed: {err:?}"
                    )));
                }
            };
        }

        /* UDC failed so this must be an error */
        return Err(zbus::fdo::Error::Failed("UDC failed".to_string()));
    }
}

pub async fn create_usbmoded_connection(daemon: Arc<Daemon>) -> Result<Connection> {
    return Ok(connection::Builder::system()?
        .name("com.meego.usb_moded")?
        .serve_at("/com/meego/usb_moded", UsbModedDBus::new(daemon))?
        .build()
        .await?);
}

/*
 * Every method call runs in a task of its own, so a call that waits, such
 * as mode_request rereading the role, never holds up the others. Gadgets
 * are only changed under the daemon lock, which set_mode shares with the
 * default mode at startup and the SIGTERM cleanup: switches never
 * interleave, but concurrent calls are not ordered.
 */
#[interface(name = "com.meego.usb_moded")]
impl UsbModedDBus {
    #[zbus(signal, name = "sig_usb_event_ind")]
    pub async fn sig_usb_event_ind(emitter: &SignalEmitter<'_>, event: String) -> zbus::Result<()>;

    #[zbus(name = "set_mode")]
    pub async fn set_mode(
        &self,
        mode: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> Result<String, zbus::fdo::Error> {
        let mut core = self.daemon.core.lock().await;
        return core.set_mode(mode, Some(&emitter)).await;
    }

    #[zbus(name = "mode_request")]
    pub async fn mode_request(&self) -> Result<String, zbus::fdo::Error> {
        println!("ℹ️  DBus: mode_request()");
        let sys = self.daemon.core.lock().await.sys.clone();
        let sys = &sys;
        /* Search for USB Role Switcher */
        for name in &discover_urss(sys) {
            let mut skipped: bool = false;
            /* When the cable is plugged in, reading the URS immediately may give 'device'
             * as role. A few ms later, it may have switched to 'host', causing no UDC
             * to be present anymore. Retry in that case until role is stable
             */
            for _n in 1..10 {
                /*
                 * Read under the lock, so never while a mode is being
                 * changed, but sleep without it: a mode switch, get_modes
                 * or the SIGTERM cleanup must not wait for these retries.
                 */
                let core = self.daemon.core.lock().await;
                if let Ok(urs) = URS::load(sys, name) {
                    let role = urs.role;
                    println!("Loaded URS: {} ({:?})", urs.name, role);

                    match role {
                        /* Host role has no additional modes */
                        URSRole::Host => return Ok("host_mode".to_string()),
                        /* Load UDC associated with URS in device role */
                        URSRole::Device => {
                            if let Some(udc) = urs.udc {
                                let mode = core.reported_mode(&udc);
                                println!("URS (role Device) UDC: {mode:?}");
                                return Ok(udcmode_to_string(mode).to_string());
                            } else {
                                eprintln!(
                                    "⚠️  URS (role Device) has no UDC assigned yet, rereading role..."
                                );
                                drop(core);
                                sleep(Duration::from_millis(1000)).await;
                                continue;
                            }
                        }
                        URSRole::Unknown => {
                            eprintln!("❌ Unknown USB role, cannot proceed");
                            return Err(zbus::fdo::Error::Failed(
                                "Unknown USB role, cannot proceed".to_string(),
                            ));
                        }
                    }
                } else {
                    skipped = true;
                }
            }

            if skipped {
                continue;
            }

            return Err(zbus::fdo::Error::Failed(
                "URS Device has no UDC assigned".to_string(),
            ));
        }

        /* No USB Role Switcher available, fallback to UDC only */
        let core = self.daemon.core.lock().await;
        for name in &discover_udcs(sys) {
            println!("⚠️  Fallback to UDC-only mode, UDC: {name}");
            if let Ok(udc) = UDC::load(sys, name) {
                let mode = core.reported_mode(&udc);
                return Ok(udcmode_to_string(mode).to_string());
            }
        }

        /* Pre-flight checks enforces that the necessary hardware is present */
        eprintln!("❌ No USB Device Controler (UDC) or USB Role Switcher (URS) available!");
        return Err(zbus::fdo::Error::Failed(
            "No UDC or URS available!".to_string(),
        ));
    }

    #[zbus(name = "get_modes")]
    pub async fn get_modes(&self) -> String {
        let core = self.daemon.core.lock().await;
        return core.available_modes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configfs::UNBIND;
    use crate::configfs::fake::FakeConfigFs;
    use crate::configuration::testing::TempRoot;
    use crate::service::fake::FakeServices;
    use crate::sysroot::fixture::SysFixture;

    const DROPIN: &str = "run/usb-signaller/usb-signaller.toml.d/50-smoo.toml";
    const SMOO: &str = "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\"]\n";

    fn locked() -> io::Result<()> {
        return Ok(());
    }

    fn lock_fails() -> io::Result<()> {
        return Err(io::Error::from_raw_os_error(libc::ENOMEM));
    }

    struct Setup {
        fs: FakeConfigFs,
        fixture: SysFixture,
        services: Arc<FakeServices>,
        daemon: Arc<Daemon>,
        runtime: tokio::runtime::Runtime,
    }

    /*
     * smoo holds udc0 with ffs.smoo and ncm.usb0 linked: the sysfs side
     * (bound gadget) is a directory tree, configfs is the fake.
     */
    fn setup(contents: &str, lock: fn() -> io::Result<()>) -> Setup {
        let root = TempRoot::new("core-config");
        root.write(DROPIN, contents);
        let config = Arc::new(Configuration::load_with_root(Some(&root.path)));

        let fixture = SysFixture::new("core");
        fixture.add_udc("udc0", "configured", Some("smoo"));
        fixture.add_gadget("smoo", "udc0", true, &[], &[]);
        fixture.add_role_switch("switch0", "device");

        let fs = FakeConfigFs::new();
        fs.add_udc("udc0");
        fs.add_gadget("smoo", &["c.1"]);
        fs.mkdir_function("smoo", "ffs.smoo").unwrap();
        fs.link("smoo", "c.1", "ffs.smoo").unwrap();
        fs.set_ffs_ready("smoo", "ffs.smoo", true);
        fs.mkdir_function("smoo", "ncm.usb0").unwrap();
        fs.link("smoo", "c.1", "ncm.usb0").unwrap();
        fs.write_udc("smoo", "udc0").unwrap();
        fs.clear_ops();

        let services = Arc::new(FakeServices::default());
        let daemon = Daemon::with_parts(
            config,
            fixture.sys.clone(),
            Arc::new(fs.clone()),
            services.clone(),
            lock,
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        return Setup {
            fs,
            fixture,
            services,
            daemon,
            runtime,
        };
    }

    impl Setup {
        fn set_mode(&self, mode: &str) -> Result<String, zbus::fdo::Error> {
            return self.runtime.block_on(async {
                let mut core = self.daemon.core.lock().await;
                core.set_mode(mode, None).await
            });
        }

        fn core<T>(&self, f: impl FnOnce(&mut Core) -> T) -> T {
            return self.runtime.block_on(async {
                let mut core = self.daemon.core.lock().await;
                f(&mut core)
            });
        }

        fn writes(&self) -> usize {
            return self
                .fs
                .ops()
                .iter()
                .filter(|r| {
                    !matches!(
                        r.op,
                        crate::configfs::fake::FakeOp::Functions(..)
                            | crate::configfs::fake::FakeOp::Configs(..)
                            | crate::configfs::fake::FakeOp::Links(..)
                            | crate::configfs::fake::FakeOp::OpenUdc(..)
                            | crate::configfs::fake::FakeOp::ReadUdc(..)
                            | crate::configfs::fake::FakeOp::FfsReady(..)
                            | crate::configfs::fake::FakeOp::ReadAttr(..)
                    )
                })
                .count();
        }
    }

    fn fdo_message(error: zbus::fdo::Error) -> String {
        let zbus::fdo::Error::Failed(message) = error else {
            panic!("unexpected error {error:?}");
        };
        return message;
    }

    #[test]
    fn startup_adopts_and_the_precomposed_default_mode_needs_no_rebind() {
        let s = setup(SMOO, locked);
        s.core(|core| core.refresh_adoption());
        assert_eq!(
            s.core(|core| core.adopted["udc0"].mode.clone()),
            UDCMode::Developer
        );
        assert!(s.core(|core| core.memory_locked));

        assert_eq!(s.set_mode("developer_mode").unwrap(), "developer_mode");
        assert_eq!(s.writes(), 0);
        assert!(s.fs.is_bound("smoo"));
        assert_eq!(
            s.services.calls(),
            vec!["start usb-signaller-developer-mode"]
        );
        /* No USB role was written */
        assert_eq!(s.fixture.read("sys/class/usb_role/switch0/role"), "device");
    }

    #[test]
    fn host_mode_and_unsupported_modes_are_refused_before_any_write() {
        let s = setup(SMOO, locked);
        for mode in [
            "host_mode",
            "mtp_ffs_mode",
            "mass_storage_mode",
            "cdrom_mode",
            "aoa_ffs_mode",
        ] {
            let error = fdo_message(s.set_mode(mode).unwrap_err());
            assert_eq!(
                error,
                format!("{mode} is not supported while gadget smoo is adopted")
            );
        }
        assert_eq!(s.writes(), 0);
        assert!(s.services.calls().is_empty());
        assert_eq!(s.fixture.read("sys/class/usb_role/switch0/role"), "device");
        assert_eq!(
            fdo_message(s.set_mode("netboot_mode").unwrap_err()),
            "Netboot mode cannot be changed"
        );
    }

    #[test]
    fn switching_modes_through_the_core() {
        let s = setup(SMOO, locked);
        assert_eq!(s.set_mode("charging_only").unwrap(), "charging_only");
        assert_eq!(
            s.fs.linked("smoo", "c.1"),
            vec![("ffs.smoo".to_string(), "ffs.smoo".to_string())]
        );
        assert!(s.fs.is_bound("smoo"));
        let mode = s.core(|core| {
            let udc = UDC::load(&core.sys, "udc0").unwrap();
            core.reported_mode(&udc)
        });
        assert_eq!(mode, UDCMode::Charging);
        assert_eq!(s.set_mode("tethering_mode").unwrap(), "tethering_mode");
        assert!(s.fs.is_bound("smoo"));
    }

    #[test]
    fn sigterm_writes_nothing_to_an_adopted_gadget() {
        let s = setup(SMOO, locked);
        s.core(|core| core.refresh_adoption());
        s.fs.clear_ops();
        s.runtime
            .block_on(async {
                let mut core = s.daemon.core.lock().await;
                core.shutdown(None).await
            })
            .unwrap();
        assert!(s.fs.ops().is_empty());
        assert!(s.services.calls().is_empty());
        assert!(s.fs.is_bound("smoo"));
        assert!(!s.fixture.exists("run/usb-signaller/state.env"));
    }

    #[test]
    fn without_locked_memory_the_gadget_is_only_protected() {
        let s = setup(SMOO, lock_fails);
        s.core(|core| core.refresh_adoption());
        assert!(s.core(|core| core.adopted.is_empty()));
        let error = fdo_message(s.set_mode("charging_only").unwrap_err());
        assert_eq!(
            error,
            "UDC udc0 is held by declared gadget smoo; not replacing it"
        );
        assert_eq!(s.writes(), 0);
    }

    /* Host role would unbind a preserved gadget, for example one serving the root filesystem */
    #[test]
    fn host_mode_is_neither_offered_nor_set_while_a_preserved_foreign_gadget_is_bound() {
        let s = setup("[main]\nforeign_gadgets = \"preserve\"\n", locked);
        s.core(|core| core.refresh_adoption());
        assert!(s.core(|core| core.adopted.is_empty()));
        assert_eq!(
            s.core(|core| core.available_modes()),
            "developer_mode,tethering_mode,charging_only,mtp_ffs_mode"
        );
        let error = fdo_message(s.set_mode("host_mode").unwrap_err());
        assert_eq!(
            error,
            "host_mode refused: foreign gadget smoo on UDC udc0 is preserved"
        );
        assert_eq!(s.writes(), 0);
        assert!(s.services.calls().is_empty());
        assert_eq!(s.fixture.read("sys/class/usb_role/switch0/role"), "device");
        assert!(s.fs.is_bound("smoo"));

        /* Under replace, host_mode is offered */
        let s = setup("[main]\nforeign_gadgets = \"replace\"\n", locked);
        assert!(
            s.core(|core| core.available_modes())
                .ends_with(",host_mode")
        );
    }

    #[test]
    fn available_modes_follow_adoption_and_allowed_modes() {
        let s = setup(SMOO, locked);
        s.core(|core| core.refresh_adoption());
        assert_eq!(
            s.core(|core| core.available_modes()),
            "developer_mode,tethering_mode,charging_only"
        );

        let s = setup(
            "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\"]\nallowed_modes = [\"charging_only\", \"developer_mode\"]\n",
            locked,
        );
        s.core(|core| core.refresh_adoption());
        assert_eq!(
            s.core(|core| core.available_modes()),
            "developer_mode,charging_only"
        );
        let error = fdo_message(s.set_mode("tethering_mode").unwrap_err());
        assert_eq!(
            error,
            "tethering_mode is not in allowed_modes for gadget smoo"
        );
    }

    /* Really unbound: its UDC attribute is empty */
    #[test]
    fn an_adopted_gadget_that_left_its_udc_is_forgotten() {
        let s = setup(SMOO, locked);
        s.core(|core| core.refresh_adoption());
        s.fs.write_udc("smoo", UNBIND).unwrap();
        s.fixture.add_udc("udc0", "not attached", Some(""));
        s.core(|core| core.refresh_adoption());
        assert!(s.core(|core| core.adopted.is_empty()));
    }

    /* A host role excursion: the UDC is removed, the gadget keeps its UDC name (K6) */
    fn host_role_excursion(s: &Setup) {
        s.fs.remove_udc("udc0");
        std::fs::remove_dir_all(s.fixture.sys.class("udc").join("udc0")).unwrap();
        s.fixture.add_role_switch("switch0", "host");
        s.fs.clear_ops();
    }

    #[test]
    fn an_adopted_gadget_whose_udc_is_away_stays_adopted_and_protected() {
        let s = setup(SMOO, locked);
        s.core(|core| core.refresh_adoption());
        host_role_excursion(&s);

        s.core(|core| core.refresh_adoption());
        assert!(s.core(|core| core.adopted.contains_key("udc0")));
        let error = fdo_message(s.set_mode("developer_mode").unwrap_err());
        assert_eq!(
            error,
            "adopted gadget smoo waits for UDC udc0 to return; not switching modes"
        );
        s.runtime
            .block_on(async {
                let mut core = s.daemon.core.lock().await;
                core.shutdown(None).await
            })
            .unwrap();
        /* No configfs write, no USB role written, no service touched */
        assert_eq!(s.writes(), 0);
        assert_eq!(s.fixture.read("sys/class/usb_role/switch0/role"), "host");
        assert!(s.services.calls().is_empty());
        assert_eq!(s.fs.udc_name("smoo").as_deref(), Some("udc0"));

        /* The UDC returns and the kernel binds the gadget again */
        s.fs.add_udc("udc0");
        s.fixture.add_udc("udc0", "configured", Some("smoo"));
        s.fixture.add_role_switch("switch0", "device");
        assert_eq!(s.set_mode("charging_only").unwrap(), "charging_only");
        assert!(s.fs.is_bound("smoo"));
    }

    #[test]
    fn a_declared_gadget_whose_udc_is_away_blocks_every_role_write() {
        let s = setup("[gadget.smoo]\npinned_functions = [\"ffs.smoo\"]\n", locked);
        host_role_excursion(&s);
        for mode in ["developer_mode", "charging_only"] {
            let error = fdo_message(s.set_mode(mode).unwrap_err());
            assert_eq!(
                error,
                "declared gadget smoo waits for UDC udc0 to return; not replacing it"
            );
        }
        s.runtime
            .block_on(async {
                let mut core = s.daemon.core.lock().await;
                core.shutdown(None).await
            })
            .unwrap();
        assert_eq!(s.writes(), 0);
        assert_eq!(s.fixture.read("sys/class/usb_role/switch0/role"), "host");
    }

    /*
     * The mode scripts source state.env: it must be gone before usb-signaller
     * switches one of its own gadgets, also when that switch fails. The
     * owned path starts services through the init system directly, so this
     * pins the order by removing the file before UDC::set_mode runs at all.
     */
    #[test]
    fn owned_switches_remove_a_stale_state_file_first() {
        let fixture = SysFixture::new("core-owned");
        fixture.add_udc("udc0", "not attached", None);
        let root = TempRoot::new("core-owned-config");
        let config = Arc::new(Configuration::load_with_root(Some(&root.path)));
        let fs = FakeConfigFs::new();
        let daemon = Daemon::with_parts(
            config,
            fixture.sys.clone(),
            Arc::new(fs),
            Arc::new(FakeServices::default()),
            locked,
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let stale = "USB_SIGNALLER_GADGET='/sys/kernel/config/usb_gadget/smoo'\nUSB_SIGNALLER_MODE='developer_mode'\nUSB_SIGNALLER_NCM_IFNAME='usb9'\n";

        /* charging_only succeeds; mass_storage_mode fails without storage_path */
        for (mode, ok) in [("charging_only", true), ("mass_storage_mode", false)] {
            fixture.root.write("run/usb-signaller/state.env", stale);
            let result = runtime.block_on(async {
                let mut core = daemon.core.lock().await;
                core.set_mode(mode, None).await
            });
            assert_eq!(result.is_ok(), ok, "{mode}: {result:?}");
            assert!(!fixture.exists("run/usb-signaller/state.env"), "{mode}");
        }
    }

    /* The real configfs, counting every call that writes */
    struct CountingConfigFs {
        inner: SysConfigFs,
        writes: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl CountingConfigFs {
        fn count(&self) {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl ConfigFs for CountingConfigFs {
        fn functions(&self, gadget: &str) -> io::Result<Vec<String>> {
            return self.inner.functions(gadget);
        }

        fn configs(&self, gadget: &str) -> io::Result<Vec<String>> {
            return self.inner.configs(gadget);
        }

        fn links(&self, gadget: &str, config: &str) -> io::Result<Vec<(String, String)>> {
            return self.inner.links(gadget, config);
        }

        fn mkdir_function(&self, gadget: &str, function: &str) -> io::Result<()> {
            self.count();
            return self.inner.mkdir_function(gadget, function);
        }

        fn rmdir_function(&self, gadget: &str, function: &str) -> io::Result<()> {
            self.count();
            return self.inner.rmdir_function(gadget, function);
        }

        fn link_function(
            &self,
            gadget: &str,
            config: &str,
            link: &str,
            from_gadget: &str,
            function: &str,
        ) -> io::Result<()> {
            self.count();
            return self
                .inner
                .link_function(gadget, config, link, from_gadget, function);
        }

        fn unlink(&self, gadget: &str, config: &str, link: &str) -> io::Result<()> {
            self.count();
            return self.inner.unlink(gadget, config, link);
        }

        fn open_udc(&self, gadget: &str) -> io::Result<Box<dyn crate::configfs::Attribute>> {
            self.count();
            return self.inner.open_udc(gadget);
        }

        fn read_udc(&self, gadget: &str) -> io::Result<String> {
            return self.inner.read_udc(gadget);
        }

        fn ffs_ready(&self, gadget: &str, function: &str) -> io::Result<Option<bool>> {
            return self.inner.ffs_ready(gadget, function);
        }

        fn entries(&self, gadget: &str, path: &str) -> io::Result<Vec<String>> {
            return self.inner.entries(gadget, path);
        }

        fn write_attr(&self, gadget: &str, path: &str, value: &str) -> io::Result<()> {
            self.count();
            return self.inner.write_attr(gadget, path, value);
        }

        fn read_attr(&self, gadget: &str, path: &str) -> io::Result<String> {
            return self.inner.read_attr(gadget, path);
        }

        fn open_window(
            &self,
            plan: &crate::window::WindowPlan,
        ) -> io::Result<Box<dyn crate::window::WindowIo>> {
            self.count();
            return self.inner.open_window(plan);
        }
    }

    /*
     * The real kernel: a gadget built like an initramfs would, with a
     * non-FunctionFS pin, bound to dummy_hcd's UDC. Needs root,
     * libcomposite, dummy_hcd, usb_f_acm and usb_f_ncm. Memory is really
     * locked, as in the daemon.
     */
    #[test]
    #[ignore = "Requires libcomposite and dummy_hcd, use ./scripts/run-tests"]
    fn adopted_gadget_on_dummy_hcd() {
        use crate::gadget::ConfigFsGadget;
        use std::fs;

        let sys = SysRoot::default();
        let udc = discover_udcs(&sys)
            .into_iter()
            .find(|udc| udc.starts_with("dummy_udc"))
            .expect("no dummy_hcd UDC");
        let gadget = sys.gadget("test-carrier");
        let _ = ConfigFsGadget::disable(&sys, "test-carrier");
        let _ = ConfigFsGadget::delete(&sys, "test-carrier");

        /* The "initramfs" gadget: acm.pin linked first, bound */
        fs::create_dir(&gadget).unwrap();
        fs::write(gadget.join("idVendor"), "0x1d6b").unwrap();
        fs::write(gadget.join("idProduct"), "0x0104").unwrap();
        fs::create_dir(gadget.join("strings/0x409")).unwrap();
        fs::write(gadget.join("strings/0x409/manufacturer"), "test").unwrap();
        fs::write(gadget.join("strings/0x409/product"), "test-carrier").unwrap();
        fs::write(gadget.join("strings/0x409/serialnumber"), "0001").unwrap();
        fs::create_dir(gadget.join("configs/c.1")).unwrap();
        fs::create_dir(gadget.join("configs/c.1/strings/0x409")).unwrap();
        fs::write(gadget.join("configs/c.1/strings/0x409/configuration"), "c").unwrap();
        fs::create_dir(gadget.join("functions/acm.pin")).unwrap();
        std::os::unix::fs::symlink(
            gadget.join("functions/acm.pin"),
            gadget.join("configs/c.1/acm.pin"),
        )
        .unwrap();
        fs::write(gadget.join("UDC"), &udc).unwrap();

        let root = TempRoot::new("dummy-hcd");
        root.write(
            DROPIN,
            "[gadget.test-carrier]\nadopt = true\npinned_functions = [\"acm.pin\"]\n",
        );
        let config = Arc::new(Configuration::load_with_root(Some(&root.path)));
        /* Keep the state file out of the host's /run */
        let test_sys = SysRoot {
            run: root.path.join("run"),
            ..SysRoot::default()
        };
        let services = Arc::new(FakeServices::default());
        let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let daemon = Daemon::with_parts(
            config,
            test_sys.clone(),
            Arc::new(CountingConfigFs {
                inner: SysConfigFs::new(test_sys),
                writes: writes.clone(),
            }),
            services,
            lock_memory,
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let links = || -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(gadget.join("configs/c.1"))
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| e.file_type().unwrap().is_symlink())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        };
        let bound = || {
            fs::read_to_string(gadget.join("UDC"))
                .unwrap()
                .trim()
                .to_string()
        };
        /*
         * The bus as dummy_hcd sees it: the UDC's state, and the device
         * number the host side gave the gadget, which changes at every
         * enumeration. Waits for the host to finish enumerating.
         */
        let udc_state = sys.class("udc").join(&udc).join("state");
        let bus = || -> (String, Option<String>) {
            let enumerated = || -> Option<String> {
                for entry in fs::read_dir("/sys/bus/usb/devices").ok()?.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("usb") || name.contains(':') {
                        continue;
                    }
                    let path = fs::canonicalize(entry.path()).ok()?;
                    if path.to_string_lossy().contains("dummy_hcd") {
                        return fs::read_to_string(path.join("devnum"))
                            .ok()
                            .map(|devnum| devnum.trim().to_string());
                    }
                }
                return None;
            };
            for _ in 0..50 {
                let state = fs::read_to_string(&udc_state)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if state == "configured"
                    && let Some(devnum) = enumerated()
                {
                    return (state, Some(devnum));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            return (
                fs::read_to_string(&udc_state).unwrap_or_default(),
                enumerated(),
            );
        };

        let result = runtime.block_on(async {
            let mut core = daemon.core.lock().await;
            let mut steps = vec![];
            for mode in ["developer_mode", "charging_only", "developer_mode"] {
                let result = core.set_mode(mode, None).await;
                steps.push((mode, result.map_err(fdo_message), links(), bound()));
            }
            let host = core.set_mode("host_mode", None).await.map_err(fdo_message);
            let before = (links(), bound(), bus());
            let written = writes.load(std::sync::atomic::Ordering::SeqCst);
            let shutdown = core.shutdown(None).await;
            std::thread::sleep(std::time::Duration::from_secs(1));
            let after = (links(), bound(), bus());
            let shutdown_writes = writes.load(std::sync::atomic::Ordering::SeqCst) - written;
            (steps, host, before, shutdown, after, shutdown_writes)
        });
        if let Ok(status) = fs::read_to_string("/proc/self/status")
            && let Some(line) = status.lines().find(|line| line.starts_with("VmLck:"))
        {
            println!("ℹ️  {}", line.trim());
        }

        let _ = ConfigFsGadget::disable(&sys, "test-carrier");
        let _ = ConfigFsGadget::delete(&sys, "test-carrier");

        let (steps, host, before, shutdown, after, shutdown_writes) = result;
        for (mode, result, links, bound) in steps {
            assert_eq!(result.as_deref(), Ok(mode), "{mode}");
            assert_eq!(bound, udc, "{mode}");
            assert!(links.contains(&"acm.pin".to_string()), "{mode}: {links:?}");
            assert_eq!(
                links.contains(&"ncm.usb0".to_string()),
                mode == "developer_mode"
            );
        }
        assert_eq!(
            host.unwrap_err(),
            "host_mode is not supported while gadget test-carrier is adopted"
        );
        assert!(shutdown.is_ok());
        /* SIGTERM: no configfs write, same links and UDC, no re-enumeration */
        assert_eq!(shutdown_writes, 0);
        assert!(before.2.1.is_some(), "the host never enumerated the gadget");
        assert_eq!(before, after);
    }
}
