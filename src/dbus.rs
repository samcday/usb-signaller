use anyhow::Result;
use std::string::String;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::time::{Duration, sleep};
use zbus::{Connection, connection, interface, object_server::SignalEmitter};

use crate::configuration::Configuration;
use crate::policy::{GadgetClass, check_host_mode, check_replaceable};
use crate::sysroot::SysRoot;
use crate::udc::{UDC, discover_udcs};
use crate::urs::URSRole;
use crate::urs::{URS, discover_urss};
use crate::utils::{string_to_udcmode, udcmode_to_string};

/*
 * State shared by every mode switch. Holding the daemon lock grants it, so
 * D-Bus calls, the default mode at startup and the SIGTERM cleanup never
 * change gadgets concurrently.
 */
pub struct Core {
    config: Arc<Configuration>,
    sys: SysRoot,
}

pub struct Daemon {
    pub core: Mutex<Core>,
    /* Configuration read once at startup */
    pub config: Arc<Configuration>,
    pub sys: SysRoot,
}

impl Daemon {
    pub fn new(config: Arc<Configuration>, sys: SysRoot) -> Arc<Self> {
        return Arc::new(Self {
            core: Mutex::new(Core {
                config: config.clone(),
                sys: sys.clone(),
            }),
            config,
            sys,
        });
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
        return core.shutdown(&emitter).await;
    }
}

impl Core {
    /*
     * Fall back to charging_only, unless a gadget that usb-signaller must not
     * replace holds a UDC. That gadget, for example one serving the root
     * filesystem, stays untouched: no configfs write.
     */
    pub async fn shutdown(&mut self, emitter: &SignalEmitter<'_>) -> Result<(), zbus::fdo::Error> {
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

        self.set_mode("charging_only", emitter).await?;
        return Ok(());
    }

    pub async fn set_mode(
        &mut self,
        mode: &str,
        emitter: &SignalEmitter<'_>,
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
        }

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
                    if let Err(error) = emitter
                        .sig_usb_event_ind(String::from("mode_requested_show_dialog"))
                        .await
                    {
                        eprintln!("❌ Failed to emit signal to show dialog: {error}");
                    }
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
                            if let Err(error) = emitter
                                .sig_usb_event_ind(String::from("mode_requested_show_dialog"))
                                .await
                            {
                                eprintln!("❌ Failed to emit signal to show dialog: {error}");
                            }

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
 * spawn = false: method calls are handled one after the other instead of in
 * a task each, so they cannot interleave configfs changes.
 */
#[interface(name = "com.meego.usb_moded", spawn = false)]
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
        return core.set_mode(mode, &emitter).await;
    }

    #[zbus(name = "mode_request")]
    pub async fn mode_request(&self) -> Result<String, zbus::fdo::Error> {
        println!("ℹ️  DBus: mode_request()");
        /* Do not report a mode while it is being changed */
        let core = self.daemon.core.lock().await;
        let sys = &core.sys;
        /* Search for USB Role Switcher */
        for name in &discover_urss(sys) {
            let mut skipped: bool = false;
            /* When the cable is plugged in, reading the URS immediately may give 'device'
             * as role. A few ms later, it may have switched to 'host', causing no UDC
             * to be present anymore. Retry in that case until role is stable
             */
            for _n in 1..10 {
                if let Ok(urs) = URS::load(sys, name) {
                    let role = urs.role;
                    println!("Loaded URS: {} ({:?})", urs.name, role);

                    match role {
                        /* Host role has no additional modes */
                        URSRole::Host => return Ok("host_mode".to_string()),
                        /* Load UDC associated with URS in device role */
                        URSRole::Device => {
                            if let Some(udc) = urs.udc {
                                let mode = udc.mode;
                                println!("URS (role Device) UDC: {mode:?}");
                                return Ok(udcmode_to_string(mode).to_string());
                            } else {
                                eprintln!(
                                    "⚠️  URS (role Device) has no UDC assigned yet, rereading role..."
                                );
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
        for name in &discover_udcs(sys) {
            println!("⚠️  Fallback to UDC-only mode, UDC: {name}");
            if let Ok(udc) = UDC::load(sys, name) {
                let mode = udc.mode;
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
            check_host_mode(&self.daemon.config, &UDC::bound_gadgets(&self.daemon.sys)).is_err();
        for name in &discover_urss(&self.daemon.sys) {
            if !host_mode_refused && URS::load(&self.daemon.sys, name).is_ok() {
                available_modes.push_str(",host_mode");
                break;
            }
        }

        return available_modes;
    }
}
