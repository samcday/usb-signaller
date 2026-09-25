/*
 * usb-signaller: replacement for usb-moded on mainline Linux Mobile devices
 * Copyright (C) 2026 Dylan Van Assche
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published
 * by the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program. If not, see <https://www.gnu.org/licenses/>.
 */

/*
 * Adopted gadgets: a gadget someone else created and bound (for example an
 * initramfs serving the root filesystem over FunctionFS), declared with
 * [gadget.<dir>] adopt = true, is managed in place instead of replaced.
 * usb-signaller links its own functions next to the pinned ones, and never
 * unlinks or removes a pin, the gadget or its configuration.
 *
 * Adopting performs no bus operation. A mode switch is a transaction:
 *
 * 1. prepare, while bound: create function directories, stop the old
 *    mode's service, open everything the window needs;
 * 2. the critical window (window.rs): unbind, relink, bind;
 * 3. finish, while bound again: remove function directories that left,
 *    record the new state, start the new mode's service.
 */

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;

use crate::configfs::ConfigFs;
use crate::configuration::{Configuration, ForeignGadgets, GadgetDeclaration, is_owned_gadget};
use crate::plan::{
    MASS_STORAGE_FUNCTION, MTP_MOUNT, MTP_SERVICE, NCM_FUNCTION, Plan, Snapshot, adopted_mode,
    classify, is_ffs, mode_functions, mode_service, plan, window_plan,
};
use crate::service::ModeServices;
use crate::sysroot::SysRoot;
use crate::udc::UDCMode;
use crate::utils::udcmode_to_string;
use crate::window::{Rung, WindowThread};

const STATE_GADGET: &str = "USB_SIGNALLER_GADGET";
const STATE_CONFIG: &str = "USB_SIGNALLER_CONFIG";
const STATE_MODE: &str = "USB_SIGNALLER_MODE";
const STATE_NCM_IFNAME: &str = "USB_SIGNALLER_NCM_IFNAME";
const STATE_CONNECTION_NAME: &str = "USB_SIGNALLER_CONNECTION_NAME";
const STATE_EPOCH: &str = "USB_SIGNALLER_EPOCH";

/* A gadget usb-signaller manages in place */
#[derive(Debug, Clone, PartialEq)]
pub struct Managed {
    pub udc: String,
    pub gadget: String,
    pub config: String,
    pub pins: BTreeSet<String>,
    pub allowed_modes: Option<BTreeSet<String>>,
    pub mode: UDCMode,
    /* Number of committed switches */
    pub epoch: u64,
}

/* What holds a UDC, and what usb-signaller may do with it */
#[derive(Debug, Clone, PartialEq)]
pub enum Port {
    /* Nothing bound */
    Free,
    /* usb-signaller-*: replaced as before */
    Owned {
        gadget: String,
    },
    /* Declared, not adopted: never touched */
    Declared {
        gadget: String,
        pins: BTreeSet<String>,
    },
    /* Neither owned nor declared: [main] foreign_gadgets decides */
    Foreign {
        gadget: String,
        policy: ForeignGadgets,
    },
    /* Declared with adopt = true and valid: managed in place */
    Adopted(Managed),
}

/*
 * Classify the gadget bound to a UDC. Adoption is validated here, with
 * fresh reads only: nothing is written.
 */
pub fn classify_port(
    config: &Configuration,
    cfs: &dyn ConfigFs,
    sys: &SysRoot,
    udc: &str,
    bound: Option<&str>,
) -> Port {
    let Some(gadget) = bound else {
        return Port::Free;
    };
    let gadget = gadget.to_string();
    if is_owned_gadget(&gadget) {
        return Port::Owned { gadget };
    }
    if config.is_broken() {
        return Port::Foreign {
            gadget,
            policy: ForeignGadgets::Preserve,
        };
    }
    let Some(declaration) = config.gadget(&gadget) else {
        return Port::Foreign {
            gadget,
            policy: config.foreign_gadgets(),
        };
    };
    if !declaration.adopt.as_ref().is_some_and(|adopt| adopt.value) {
        return Port::Declared {
            gadget,
            pins: declaration.pins(),
        };
    }
    return match validate(cfs, sys, declaration, &gadget, udc) {
        Ok(managed) => Port::Adopted(managed),
        Err(err) => {
            eprintln!("❌ Not adopting {gadget}: {err}");
            Port::Declared {
                gadget,
                pins: declaration.pins(),
            }
        }
    };
}

/* Check that a declared gadget can be adopted, and read its current mode */
pub fn validate(
    cfs: &dyn ConfigFs,
    sys: &SysRoot,
    declaration: &GadgetDeclaration,
    gadget: &str,
    udc: &str,
) -> anyhow::Result<Managed> {
    let pins = declaration.pins();
    if pins.is_empty() {
        return Err(anyhow::anyhow!(
            "adopt = true needs at least one pinned function"
        ));
    }
    if declaration
        .keep_identity
        .as_ref()
        .is_some_and(|keep| !keep.value)
    {
        return Err(anyhow::anyhow!(
            "keep_identity = false is not supported yet"
        ));
    }

    let bound = cfs.read_udc(gadget)?;
    if bound != udc {
        return Err(anyhow::anyhow!(
            "not bound to UDC {udc} (its UDC attribute reads '{bound}')"
        ));
    }

    let configs = cfs.configs(gadget)?;
    let config = match &declaration.config {
        Some(config) => {
            if !configs.contains(&config.value) {
                return Err(anyhow::anyhow!(
                    "configuration {} does not exist",
                    config.value
                ));
            }
            config.value.clone()
        }
        None if configs.len() == 1 => configs[0].clone(),
        None => {
            return Err(anyhow::anyhow!(
                "it has {} configurations; set config to the one to manage",
                configs.len()
            ));
        }
    };

    let functions = cfs.functions(gadget)?;
    for pin in &pins {
        if !functions.contains(pin) {
            return Err(anyhow::anyhow!("pinned function {pin} does not exist"));
        }
    }

    let snapshot = read_snapshot(cfs, sys, gadget, &config, &pins)?;
    for pin in &pins {
        if !snapshot.linked(pin) {
            return Err(anyhow::anyhow!(
                "pinned function {pin} is not linked in {gadget}/{config}"
            ));
        }
        if snapshot.ready.get(pin) == Some(&Some(false)) {
            return Err(anyhow::anyhow!("pinned function {pin} is not ready"));
        }
    }

    return Ok(Managed {
        udc: udc.to_string(),
        gadget: gadget.to_string(),
        config,
        pins,
        allowed_modes: declaration
            .allowed_modes
            .as_ref()
            .map(|(modes, _)| modes.clone()),
        mode: snapshot.mode,
        epoch: 0,
    });
}

/* Read an adopted gadget through new handles, and classify its mode */
pub fn read_snapshot(
    cfs: &dyn ConfigFs,
    sys: &SysRoot,
    gadget: &str,
    config: &str,
    pins: &BTreeSet<String>,
) -> anyhow::Result<Snapshot> {
    let udc = cfs.read_udc(gadget)?;
    let links = cfs.links(gadget, config)?;
    let function_dirs: BTreeSet<String> = cfs.functions(gadget)?.into_iter().collect();

    let mut ready = BTreeMap::new();
    for (_, function) in links.iter().filter(|(_, f)| is_ffs(f)) {
        ready.insert(function.clone(), cfs.ffs_ready(gadget, function)?);
    }

    let others: BTreeSet<&str> = links
        .iter()
        .map(|(_, f)| f.as_str())
        .filter(|f| !pins.contains(*f))
        .collect();
    /* The mode the last switch recorded, when it recorded this gadget and configuration */
    let state = read_state_env(sys);
    let recorded = if state.get(STATE_GADGET) == Some(&sys.gadget(gadget).display().to_string())
        && state.get(STATE_CONFIG).map(String::as_str) == Some(config)
    {
        state
            .get(STATE_MODE)
            .map(String::as_str)
            .and_then(adopted_mode)
    } else {
        None
    };
    let cdrom = others.contains(MASS_STORAGE_FUNCTION)
        && cfs
            .read_attr(gadget, "functions/mass_storage.0/lun.0/cdrom")
            .is_ok_and(|value| value == "1");

    return Ok(Snapshot {
        gadget: gadget.to_string(),
        config: config.to_string(),
        udc,
        mode: classify(&others, pins, recorded.as_ref(), cdrom),
        links,
        function_dirs,
        ready,
    });
}

/* KEY='value' lines of the state file; missing or unreadable means empty */
pub fn read_state_env(sys: &SysRoot) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let Ok(contents) = fs::read_to_string(sys.state_env()) else {
        return values;
    };

    for line in contents.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(key.trim().to_string(), shell_unquote(value.trim()));
    }

    return values;
}

/* The inverse of shell_quote: 'it'\''s' -> it's */
fn shell_unquote(value: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            out.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\'' => quoted = !quoted,
            '\\' if !quoted => escaped = true,
            _ => out.push(c),
        }
    }
    return out;
}

fn shell_quote(value: &str) -> String {
    return format!("'{}'", value.replace('\'', "'\\''"));
}

/*
 * Write the state file for the mode scripts: tmp file + rename, so a reader
 * never sees half of it. It is only a hint: the composition is always read
 * from configfs again.
 */
pub fn write_state_env(sys: &SysRoot, cfs: &dyn ConfigFs, managed: &Managed) -> anyhow::Result<()> {
    let path = sys.state_env();
    let directory = path.parent().unwrap();
    fs::create_dir_all(directory)?;

    let mut lines = vec![
        (
            STATE_GADGET,
            sys.gadget(&managed.gadget).display().to_string(),
        ),
        (STATE_CONFIG, managed.config.clone()),
        (
            STATE_MODE,
            udcmode_to_string(managed.mode.clone()).to_string(),
        ),
    ];
    if matches!(managed.mode, UDCMode::Developer | UDCMode::Tethering) {
        if let Ok(ifname) =
            cfs.read_attr(&managed.gadget, &format!("functions/{NCM_FUNCTION}/ifname"))
        {
            lines.push((STATE_NCM_IFNAME, ifname));
        }
        let connection = match managed.mode {
            UDCMode::Tethering => "Tethering Mode",
            _ => "Developer Mode",
        };
        lines.push((STATE_CONNECTION_NAME, connection.to_string()));
    }
    lines.push((STATE_EPOCH, managed.epoch.to_string()));

    let temporary = directory.join(".state.env.tmp");
    let mut file = fs::File::create(&temporary)?;
    for (key, value) in lines {
        writeln!(file, "{key}={}", shell_quote(&value))?;
    }
    file.sync_all()?;
    fs::rename(&temporary, &path)?;

    return Ok(());
}

/* Remove the state file: the mode scripts then find usb-signaller's own gadgets as before */
pub fn clear_state_env(sys: &SysRoot) {
    let _ = fs::remove_file(sys.state_env());
}

/*
 * What set_mode(mode) would do on every UDC, from live configfs, without
 * writing anything or locking memory. The boolean is false when the switch
 * would be refused.
 */
pub fn plan_report(
    config: &Configuration,
    cfs: &dyn ConfigFs,
    sys: &SysRoot,
    mode: &str,
) -> (String, bool) {
    let mut report = String::new();
    let mut ok = true;

    if config.is_broken() {
        report.push_str(
            "Configuration is broken: nothing is adopted and every gadget usb-signaller does not own is preserved\n",
        );
    }
    for udc in crate::udc::discover_udcs(sys) {
        let bound = crate::udc::UDC::bound_gadget_name(sys, &udc);
        match classify_port(config, cfs, sys, &udc, bound.as_deref()) {
            Port::Free => {
                report.push_str(&format!("{udc}: free\n"));
            }
            Port::Owned { gadget } => {
                report.push_str(&format!("{udc}: {gadget} (owned): replaced for {mode}\n"));
            }
            Port::Declared { gadget, .. } => {
                report.push_str(&format!(
                    "{udc}: {gadget} (declared): never replaced; {mode} is refused\n"
                ));
                ok = false;
            }
            Port::Foreign { gadget, policy } => {
                if policy == ForeignGadgets::Preserve {
                    report.push_str(&format!(
                        "{udc}: {gadget} (foreign, preserve): never replaced; {mode} is refused\n"
                    ));
                    ok = false;
                } else {
                    report.push_str(&format!(
                        "{udc}: {gadget} (foreign, replace): replaced for {mode}\n"
                    ));
                }
            }
            Port::Adopted(managed) => {
                report.push_str(&format!(
                    "{udc}: {} (adoptable), pins {}\n",
                    managed.gadget,
                    managed
                        .pins
                        .iter()
                        .cloned()
                        .collect::<Vec<String>>()
                        .join(", ")
                ));
                let planned = match adopted_mode(mode) {
                    None => Err(anyhow::anyhow!(
                        "{mode} is not supported while gadget {} is adopted",
                        managed.gadget
                    )),
                    Some(target) => {
                        read_snapshot(cfs, sys, &managed.gadget, &managed.config, &managed.pins)
                            .and_then(|snapshot| {
                                plan(
                                    &snapshot,
                                    &managed.pins,
                                    &target,
                                    managed.allowed_modes.as_ref(),
                                )
                            })
                    }
                };
                match planned {
                    Ok(plan) => report.push_str(&plan.to_string()),
                    Err(err) => {
                        report.push_str(&format!("  refused: {err}\n"));
                        ok = false;
                    }
                }
            }
        }
    }

    return (report, ok);
}

/* What a transaction needs besides the adopted gadget */
pub struct Context<'a> {
    pub sys: &'a SysRoot,
    pub cfs: &'a dyn ConfigFs,
    pub services: &'a dyn ModeServices,
    pub window: &'a WindowThread,
}

impl Context<'_> {
    fn stop(&self, service: Option<&str>) {
        if let Some(service) = service
            && let Err(err) = self.services.stop(service)
        {
            eprintln!("⚠️  Failed to stop {service}: {err:?}");
        }
    }

    fn start(&self, service: Option<&str>) -> anyhow::Result<()> {
        if let Some(service) = service {
            self.services.start(service)?;
        }
        return Ok(());
    }

    /* Record a new mode: epoch and state file */
    fn commit(&self, managed: &mut Managed, mode: UDCMode) {
        managed.mode = mode;
        managed.epoch += 1;
        if let Err(err) = write_state_env(self.sys, self.cfs, managed) {
            eprintln!(
                "⚠️  Failed to write {}: {err:?}",
                self.sys.state_env().display()
            );
        }
    }

    /* Remove function directories created in prepare; they may be linked, then this fails */
    fn undo(&self, managed: &Managed, created: &[String]) {
        for function in created {
            if let Err(err) = self.cfs.rmdir_function(&managed.gadget, function) {
                eprintln!(
                    "⚠️  Failed to remove {}/functions/{function}: {err}",
                    managed.gadget
                );
            }
        }
    }

    /* Everything before the unbind; on failure, the bus was never touched */
    fn prepare(
        &self,
        managed: &Managed,
        plan: &Plan,
        created: &mut Vec<String>,
    ) -> anyhow::Result<()> {
        for function in &plan.create {
            self.cfs
                .mkdir_function(&managed.gadget, function)
                .map_err(|err| {
                    anyhow::anyhow!("creating {}/functions/{function}: {err}", managed.gadget)
                })?;
            created.push(function.clone());
        }

        /*
         * Unbinding with any LUN busy on its backing file would wait
         * forever: eject every LUN, not only lun.0, while still bound.
         */
        if plan.forced_eject {
            let function = format!("functions/{MASS_STORAGE_FUNCTION}");
            let luns = self
                .cfs
                .entries(&managed.gadget, &function)
                .map_err(|err| {
                    anyhow::anyhow!("listing the LUNs of {MASS_STORAGE_FUNCTION}: {err}")
                })?;
            for lun in luns.iter().filter(|entry| entry.starts_with("lun.")) {
                self.cfs
                    .write_attr(
                        &managed.gadget,
                        &format!("{function}/{lun}/forced_eject"),
                        "1",
                    )
                    .map_err(|err| {
                        anyhow::anyhow!("forced_eject of {MASS_STORAGE_FUNCTION}/{lun}: {err}")
                    })?;
            }
        }

        return Ok(());
    }
}

/* Whether exactly the pins and the functions of 'target' are linked */
fn composed(ctx: &Context<'_>, managed: &Managed, target: &UDCMode) -> anyhow::Result<bool> {
    let linked: BTreeSet<String> = ctx
        .cfs
        .links(&managed.gadget, &managed.config)?
        .into_iter()
        .map(|(_, function)| function)
        .collect();
    let mut expected = managed.pins.clone();
    expected.extend(
        mode_functions(target)
            .unwrap_or_default()
            .iter()
            .map(|f| f.to_string()),
    );
    return Ok(linked == expected);
}

/*
 * Switch an adopted gadget to a mode. Only charging_only, developer_mode
 * and tethering_mode are supported so far; everything else is refused
 * before anything is touched.
 */
pub async fn set_mode_adopted(
    ctx: &Context<'_>,
    managed: &mut Managed,
    mode: &str,
) -> anyhow::Result<UDCMode> {
    let gadget = managed.gadget.clone();
    let Some(target) = adopted_mode(mode) else {
        return Err(anyhow::anyhow!(
            "{mode} is not supported while gadget {gadget} is adopted"
        ));
    };

    /* 0. Gate: bound as adopted, read through new handles, nothing written */
    let snapshot = read_snapshot(ctx.cfs, ctx.sys, &gadget, &managed.config, &managed.pins)?;
    if snapshot.udc != managed.udc {
        return Err(anyhow::anyhow!(
            "adopted gadget {gadget} is not bound to UDC {} (its UDC attribute reads '{}')",
            managed.udc,
            snapshot.udc
        ));
    }
    managed.mode = snapshot.mode.clone();
    let plan = plan(
        &snapshot,
        &managed.pins,
        &target,
        managed.allowed_modes.as_ref(),
    )?;
    print!("ℹ️  Plan for adopted gadget {plan}");

    /* Same composition: no configfs write, no disconnect */
    if !plan.rebind() {
        ctx.stop(plan.services.stop);
        ctx.commit(managed, target.clone());
        ctx.start(plan.services.start)
            .map_err(|err| anyhow::anyhow!("{mode} is set but its service failed: {err:?}"))?;
        return Ok(target);
    }

    /* 1. Prepare, while bound: the root filesystem is reachable */
    let mut created = vec![];
    if let Err(err) = ctx.prepare(managed, &plan, &mut created) {
        ctx.undo(managed, &created);
        return Err(err);
    }
    ctx.stop(plan.services.stop);
    let window = window_plan(&snapshot, &plan, &managed.pins, &managed.udc);
    let io = match ctx.cfs.open_window(&window) {
        Ok(io) => io,
        Err(err) => {
            ctx.undo(managed, &created);
            let _ = ctx.start(plan.services.stop);
            return Err(anyhow::anyhow!(
                "opening {gadget} for the switch failed: {err}"
            ));
        }
    };
    println!("ℹ️  Rebinding {gadget} on UDC {}", managed.udc);
    let _ = std::io::stdout().flush();

    /*
     * 2. The critical window, on the memory-locked window thread. It fails
     * only when the thread is gone before it started (a panic inside a
     * window aborts the process): the bus was not touched.
     */
    let (outcome, window) = match ctx.window.run(io, window).await {
        Ok(result) => result,
        Err(err) => {
            ctx.undo(managed, &created);
            let _ = ctx.start(plan.services.stop);
            return Err(err.context(format!("switching {gadget} to {mode}")));
        }
    };

    /* 3. Finish, bound again */
    println!("ℹ️  {}", outcome.describe(&window));
    /* Someone else may have changed the links while the gadget was unbound */
    let mut rung = outcome.rung;
    if rung == Rung::Target && !composed(ctx, managed, &target).unwrap_or(false) {
        eprintln!("⚠️  {gadget} was bound, but not with the composition of {mode}");
        rung = Rung::RecoveredByOther;
    }
    match rung {
        Rung::Target => {
            /* The MTP function is no longer bound: its daemon may go now */
            if plan.stop_mtp {
                ctx.stop(Some(MTP_SERVICE));
                if let Err(err) = ctx.services.umount_functionfs(MTP_MOUNT) {
                    eprintln!("⚠️  Failed to unmount {MTP_MOUNT}: {err:?}");
                }
            }
            for function in &plan.destroy {
                if let Err(err) = ctx.cfs.rmdir_function(&gadget, function) {
                    eprintln!("⚠️  Failed to remove {gadget}/functions/{function}: {err}");
                }
            }
            ctx.commit(managed, target.clone());
            ctx.start(plan.services.start).map_err(|err| {
                anyhow::anyhow!("{gadget} is composed for {mode} but its service failed: {err:?}")
            })?;
            return Ok(target);
        }
        Rung::Untouched => {
            ctx.undo(managed, &created);
            let _ = ctx.start(plan.services.stop);
            return Err(anyhow::anyhow!(
                "unbinding {gadget} failed ({}); nothing changed",
                outcome.cause(&window)
            ));
        }
        Rung::Previous | Rung::PinsOnly | Rung::RecoveredByOther => {
            ctx.undo(managed, &created);
            let now = match read_snapshot(ctx.cfs, ctx.sys, &gadget, &managed.config, &managed.pins)
            {
                Ok(snapshot) => snapshot.mode,
                Err(err) => {
                    eprintln!("⚠️  Cannot read {gadget} after the failed switch: {err:?}");
                    UDCMode::Unknown
                }
            };
            ctx.commit(managed, now.clone());
            if let Err(err) = ctx.start(mode_service(&now)) {
                eprintln!("⚠️  Failed to start the service of {now:?}: {err:?}");
            }
            return Err(anyhow::anyhow!(
                "switching {gadget} to {mode} failed ({}); it is bound in {} ({:?})",
                outcome.cause(&window),
                udcmode_to_string(now),
                outcome.rung
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configfs::UNBIND;
    use crate::configfs::fake::{FakeConfigFs, FakeOp, FakeRecord, FakeState};
    use crate::configuration::testing::TempRoot;
    use crate::service::fake::FakeServices;
    use crate::sysroot::fixture::SysFixture;

    const DROPIN: &str = "run/usb-signaller/usb-signaller.toml.d/50-smoo.toml";
    const SMOO: &str = "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\"]\n";

    fn config(contents: &str) -> Configuration {
        let root = TempRoot::new("adopt-config");
        root.write(DROPIN, contents);
        return Configuration::load_with_root(Some(&root.path));
    }

    /* The smoo liveboot gadget: ffs.smoo linked first, optionally ncm.usb0, bound to udc0 */
    fn smoo(with_ncm: bool) -> FakeConfigFs {
        let fs = FakeConfigFs::new();
        fs.add_udc("udc0");
        fs.add_gadget("smoo", &["c.1"]);
        fs.mkdir_function("smoo", "ffs.smoo").unwrap();
        fs.link("smoo", "c.1", "ffs.smoo").unwrap();
        fs.set_ffs_ready("smoo", "ffs.smoo", true);
        if with_ncm {
            fs.mkdir_function("smoo", "ncm.usb0").unwrap();
            fs.link("smoo", "c.1", "ncm.usb0").unwrap();
        }
        fs.write_udc("smoo", "udc0").unwrap();
        fs.set_attr("smoo", "functions/ncm.usb0/ifname", "usb0");
        fs.clear_ops();
        return fs;
    }

    fn adopt(fs: &FakeConfigFs, sys: &SysRoot) -> Managed {
        return adopt_with(fs, sys, SMOO);
    }

    fn adopt_with(fs: &FakeConfigFs, sys: &SysRoot, contents: &str) -> Managed {
        let config = config(contents);
        let Port::Adopted(managed) = classify_port(&config, fs, sys, "udc0", Some("smoo")) else {
            panic!("not adopted");
        };
        return managed;
    }

    struct Harness {
        fs: FakeConfigFs,
        fixture: SysFixture,
        services: FakeServices,
        window: WindowThread,
        runtime: tokio::runtime::Runtime,
    }

    impl Harness {
        /* Service calls go into the configfs fake's log, in one order with its calls */
        fn new(with_ncm: bool) -> Self {
            let fs = smoo(with_ncm);
            let services = FakeServices::logged(&fs);
            return Self {
                fs,
                fixture: SysFixture::new("adopt"),
                services,
                window: WindowThread::spawn().unwrap(),
                runtime: tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap(),
            };
        }

        fn switch(&self, managed: &mut Managed, mode: &str) -> anyhow::Result<UDCMode> {
            let ctx = Context {
                sys: &self.fixture.sys,
                cfs: &self.fs,
                services: &self.services,
                window: &self.window,
            };
            return self.runtime.block_on(set_mode_adopted(&ctx, managed, mode));
        }

        fn functions(&self) -> Vec<String> {
            return self
                .fs
                .linked("smoo", "c.1")
                .into_iter()
                .map(|(_, f)| f)
                .collect();
        }
    }

    fn writes(ops: &[FakeRecord]) -> Vec<FakeOp> {
        return ops
            .iter()
            .filter(|r| {
                matches!(
                    r.op,
                    FakeOp::Mkdir(..)
                        | FakeOp::Rmdir(..)
                        | FakeOp::Link { .. }
                        | FakeOp::Unlink(..)
                        | FakeOp::WriteUdc(..)
                        | FakeOp::WriteAttr(..)
                )
            })
            .map(|r| r.op.clone())
            .collect();
    }

    #[test]
    fn adopting_reads_only_and_classifies_the_mode() {
        let fixture = SysFixture::new("adopt-classify");
        let fs = smoo(true);
        let managed = adopt(&fs, &fixture.sys);
        assert_eq!(managed.config, "c.1");
        assert_eq!(managed.mode, UDCMode::Developer);
        assert!(writes(&fs.ops()).is_empty());

        let fs = smoo(false);
        assert_eq!(adopt(&fs, &fixture.sys).mode, UDCMode::Charging);
    }

    #[test]
    fn tethering_is_recognised_from_the_state_file() {
        let h = Harness::new(true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.switch(&mut managed, "tethering_mode").unwrap();
        assert_eq!(adopt(&h.fs, &h.fixture.sys).mode, UDCMode::Tethering);
    }

    const SMOO_NCM_PINNED: &str =
        "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\", \"ncm.usb0\"]\n";

    /*
     * With ncm.usb0 pinned, developer mode links nothing next to the pins,
     * just like charging_only: the state file tells them apart.
     */
    #[test]
    fn a_pinned_ncm_is_classified_from_the_state_file() {
        let h = Harness::new(true);
        let mut managed = adopt_with(&h.fs, &h.fixture.sys, SMOO_NCM_PINNED);
        /* Nothing recorded yet: the links decide */
        assert_eq!(managed.mode, UDCMode::Charging);

        h.switch(&mut managed, "developer_mode").unwrap();
        assert_eq!(
            adopt_with(&h.fs, &h.fixture.sys, SMOO_NCM_PINNED).mode,
            UDCMode::Developer
        );

        /* Leaving developer mode stops its service, without touching configfs */
        h.services.clear();
        h.fs.clear_ops();
        assert_eq!(
            h.switch(&mut managed, "charging_only").unwrap(),
            UDCMode::Charging
        );
        assert_eq!(
            h.services.calls(),
            vec!["stop usb-signaller-developer-mode"]
        );
        assert!(writes(&h.fs.ops()).is_empty());
        assert_eq!(h.functions(), vec!["ffs.smoo", "ncm.usb0"]);
        assert_eq!(
            adopt_with(&h.fs, &h.fixture.sys, SMOO_NCM_PINNED).mode,
            UDCMode::Charging
        );
    }

    /* The state file only counts for the gadget and configuration it records */
    #[test]
    fn a_state_file_for_another_gadget_or_configuration_is_ignored() {
        let h = Harness::new(true);
        let managed = adopt_with(&h.fs, &h.fixture.sys, SMOO_NCM_PINNED);
        for (gadget, config) in [("other", "c.1"), ("smoo", "c.2")] {
            for mode in [UDCMode::Developer, UDCMode::Tethering] {
                let stale = Managed {
                    gadget: gadget.to_string(),
                    config: config.to_string(),
                    mode: mode.clone(),
                    ..managed.clone()
                };
                write_state_env(&h.fixture.sys, &h.fs, &stale).unwrap();
                let context = format!("{gadget}/{config} in {mode:?}");
                /* ncm.usb0 pinned: the links say charging_only */
                assert_eq!(
                    adopt_with(&h.fs, &h.fixture.sys, SMOO_NCM_PINNED).mode,
                    UDCMode::Charging,
                    "{context}"
                );
                /* ncm.usb0 not pinned: the links say developer_mode */
                assert_eq!(
                    adopt(&h.fs, &h.fixture.sys).mode,
                    UDCMode::Developer,
                    "{context}"
                );
            }
        }
    }

    #[test]
    fn adoption_fails_closed() {
        let fixture = SysFixture::new("adopt-refuse");
        let cases: Vec<(&str, FakeConfigFs, &str)> = vec![
            (
                "[gadget.smoo]\nadopt = true\n",
                smoo(false),
                "needs at least one pinned function",
            ),
            (
                "[gadget.smoo]\nadopt = true\nkeep_identity = false\npinned_functions = [\"ffs.smoo\"]\n",
                smoo(false),
                "keep_identity = false is not supported yet",
            ),
            (
                "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.other\"]\n",
                smoo(false),
                "pinned function ffs.other does not exist",
            ),
            (
                SMOO,
                {
                    let fs = smoo(false);
                    fs.set_ffs_ready("smoo", "ffs.smoo", false);
                    fs
                },
                "pinned function ffs.smoo is not ready",
            ),
            (
                SMOO,
                {
                    let fs = smoo(false);
                    fs.add_gadget("smoo", &["c.2"]);
                    fs
                },
                "it has 2 configurations",
            ),
            (
                "[gadget.smoo]\nadopt = true\nconfig = \"c.9\"\npinned_functions = [\"ffs.smoo\"]\n",
                smoo(false),
                "configuration c.9 does not exist",
            ),
            (
                SMOO,
                {
                    let fs = smoo(false);
                    fs.write_udc("smoo", UNBIND).unwrap();
                    fs
                },
                "not bound to UDC udc0",
            ),
            (
                SMOO,
                {
                    let fs = smoo(false);
                    fs.write_udc("smoo", UNBIND).unwrap();
                    fs.mkdir_function("smoo", "acm.GS0").unwrap();
                    fs.unlink("smoo", "c.1", "ffs.smoo").unwrap();
                    fs.link("smoo", "c.1", "acm.GS0").unwrap();
                    fs.write_udc("smoo", "udc0").unwrap();
                    fs
                },
                "pinned function ffs.smoo is not linked",
            ),
        ];
        for (contents, fs, expected) in cases {
            fs.clear_ops();
            let config = config(contents);
            let error = validate(
                &fs,
                &fixture.sys,
                config.gadget("smoo").unwrap(),
                "smoo",
                "udc0",
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains(expected), "{error} lacks {expected}");
            /* The gadget stays declared: protected, not adopted */
            assert!(matches!(
                classify_port(&config, &fs, &fixture.sys, "udc0", Some("smoo")),
                Port::Declared { .. }
            ));
            assert!(writes(&fs.ops()).is_empty());
        }
    }

    #[test]
    fn declared_gadgets_without_adopt_and_broken_configurations_are_not_adopted() {
        let fixture = SysFixture::new("adopt-ports");
        let fs = smoo(false);
        let declared = config("[gadget.smoo]\npinned_functions = [\"ffs.smoo\"]\n");
        assert!(matches!(
            classify_port(&declared, &fs, &fixture.sys, "udc0", Some("smoo")),
            Port::Declared { .. }
        ));
        let broken = config("[gadget.smoo]\nadopt = true\npinned_function = [\"ffs.smoo\"]\n");
        assert_eq!(
            classify_port(&broken, &fs, &fixture.sys, "udc0", Some("smoo")),
            Port::Foreign {
                gadget: "smoo".into(),
                policy: ForeignGadgets::Preserve
            }
        );
        assert_eq!(
            classify_port(&declared, &fs, &fixture.sys, "udc0", None),
            Port::Free
        );
        assert_eq!(
            classify_port(
                &declared,
                &fs,
                &fixture.sys,
                "udc0",
                Some("usb-signaller-developer")
            ),
            Port::Owned {
                gadget: "usb-signaller-developer".into()
            }
        );
    }

    #[test]
    fn plan_report_describes_without_writing() {
        let fixture = SysFixture::new("adopt-plan");
        fixture.add_udc("udc0", "configured", Some("smoo"));
        fixture.add_gadget("smoo", "udc0", true, &[], &[]);
        fixture.add_udc("udc1", "not attached", Some(""));
        let fs = smoo(true);
        let config = config(SMOO);

        let (report, ok) = plan_report(&config, &fs, &fixture.sys, "charging_only");
        assert!(ok);
        assert!(
            report.contains("udc0: smoo (adoptable), pins ffs.smoo"),
            "{report}"
        );
        assert!(
            report.contains("smoo/c.1: developer_mode -> charging_only"),
            "{report}"
        );
        assert!(
            report.contains("window (unbound): unlink ncm.usb0; link -; bind"),
            "{report}"
        );
        assert!(
            report.contains("finish (bound): remove ncm.usb0"),
            "{report}"
        );
        assert!(report.contains("udc1: free"), "{report}");

        let (report, ok) = plan_report(&config, &fs, &fixture.sys, "developer_mode");
        assert!(ok);
        assert!(report.contains("composition unchanged"), "{report}");

        let (report, ok) = plan_report(&config, &fs, &fixture.sys, "host_mode");
        assert!(!ok);
        assert!(
            report.contains("refused: host_mode is not supported while gadget smoo is adopted")
        );
        assert!(writes(&fs.ops()).is_empty());
    }

    #[test]
    fn a_missing_ready_attribute_counts_as_ready() {
        let fixture = SysFixture::new("adopt-old-kernel");
        let fs = smoo(false);
        fs.remove_ready_attr("smoo", "ffs.smoo");
        adopt(&fs, &fixture.sys);
    }

    #[test]
    fn developer_to_charging_to_developer() {
        let h = Harness::new(true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);

        assert_eq!(
            h.switch(&mut managed, "charging_only").unwrap(),
            UDCMode::Charging
        );
        assert_eq!(h.functions(), vec!["ffs.smoo"]);
        assert!(!h.fs.has_function("smoo", "ncm.usb0"));
        assert!(h.fs.is_bound("smoo"));
        assert_eq!(
            h.services.calls(),
            vec!["stop usb-signaller-developer-mode"]
        );

        h.services.clear();
        assert_eq!(
            h.switch(&mut managed, "developer_mode").unwrap(),
            UDCMode::Developer
        );
        /* The pin keeps interface 0: new links go after it */
        assert_eq!(h.functions(), vec!["ffs.smoo", "ncm.usb0"]);
        assert!(h.fs.is_bound("smoo"));
        assert_eq!(
            h.services.calls(),
            vec!["start usb-signaller-developer-mode"]
        );
        assert_eq!(managed.epoch, 2);

        let state = read_state_env(&h.fixture.sys);
        assert_eq!(state[STATE_MODE], "developer_mode");
        assert_eq!(state[STATE_NCM_IFNAME], "usb0");
        assert_eq!(state[STATE_CONNECTION_NAME], "Developer Mode");
        assert_eq!(state[STATE_CONFIG], "c.1");
        assert_eq!(state[STATE_EPOCH], "2");
        assert!(state[STATE_GADGET].ends_with("/sys/kernel/config/usb_gadget/smoo"));
    }

    #[test]
    fn same_mode_and_developer_tethering_swaps_write_nothing_to_configfs() {
        let h = Harness::new(true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.fs.clear_ops();

        h.switch(&mut managed, "developer_mode").unwrap();
        h.switch(&mut managed, "tethering_mode").unwrap();
        h.switch(&mut managed, "developer_mode").unwrap();
        assert!(writes(&h.fs.ops()).is_empty());
        assert_eq!(
            h.services.calls(),
            vec![
                "start usb-signaller-developer-mode",
                "stop usb-signaller-developer-mode",
                "start usb-signaller-tethering-mode",
                "stop usb-signaller-tethering-mode",
                "start usb-signaller-developer-mode",
            ]
        );
    }

    #[test]
    fn unsupported_modes_are_refused_without_touching_anything() {
        let h = Harness::new(true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.fs.clear_ops();
        for mode in [
            "mtp_ffs_mode",
            "mass_storage_mode",
            "cdrom_mode",
            "aoa_ffs_mode",
            "host_mode",
            "netboot_mode",
            "bogus",
        ] {
            let error = h.switch(&mut managed, mode).unwrap_err().to_string();
            assert_eq!(
                error,
                format!("{mode} is not supported while gadget smoo is adopted")
            );
        }
        assert!(h.fs.ops().is_empty());
        assert!(h.services.calls().is_empty());
    }

    #[test]
    fn unmanaged_functions_block_switches() {
        let h = Harness::new(false);
        h.fs.write_udc("smoo", UNBIND).unwrap();
        h.fs.mkdir_function("smoo", "acm.GS0").unwrap();
        h.fs.link("smoo", "c.1", "acm.GS0").unwrap();
        h.fs.write_udc("smoo", "udc0").unwrap();
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        assert_eq!(managed.mode, UDCMode::Unknown);
        h.fs.clear_ops();
        let error = h.switch(&mut managed, "charging_only").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("acm.GS0 linked in smoo/c.1 is neither pinned nor managed")
        );
        assert!(writes(&h.fs.ops()).is_empty());
    }

    #[test]
    fn a_failing_service_is_reported_after_the_composition() {
        let h = Harness::new(false);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.services.fail_start("usb-signaller-developer-mode");
        let error = h.switch(&mut managed, "developer_mode").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("composed for developer_mode but its service failed")
        );
        assert_eq!(h.functions(), vec!["ffs.smoo", "ncm.usb0"]);
        assert_eq!(managed.mode, UDCMode::Developer);
    }

    /* Someone else composed a mass storage function with two busy LUNs */
    #[test]
    fn leaving_mass_storage_force_ejects_every_lun_while_bound() {
        let h = Harness::new(false);
        h.fs.write_udc("smoo", UNBIND).unwrap();
        h.fs.mkdir_function("smoo", "mass_storage.0").unwrap();
        h.fs.link("smoo", "c.1", "mass_storage.0").unwrap();
        h.fs.write_udc("smoo", "udc0").unwrap();
        h.fs.set_lun_busy("smoo", "mass_storage.0", true);
        h.fs.set_busy("smoo", "mass_storage.0", "lun.1", true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        assert_eq!(managed.mode, UDCMode::MassStorage);
        h.fs.clear_ops();

        h.switch(&mut managed, "charging_only").unwrap();
        assert!(!h.fs.deadlocked());
        assert_eq!(h.functions(), vec!["ffs.smoo"]);
        assert!(!h.fs.has_function("smoo", "mass_storage.0"));

        let ops = h.fs.ops();
        let unbind = ops
            .iter()
            .position(|r| r.window && r.op == FakeOp::WriteUdc("smoo".into(), UNBIND.into()))
            .unwrap();
        for lun in ["lun.0", "lun.1"] {
            let eject = FakeOp::WriteAttr(
                "smoo".into(),
                format!("functions/mass_storage.0/{lun}/forced_eject"),
                "1".into(),
            );
            let index = ops.iter().position(|r| r.op == eject);
            assert!(index.is_some_and(|i| i < unbind), "{lun}: {ops:#?}");
        }
    }

    /*
     * The window thread is gone: the window never ran, so the gadget is
     * still bound; prepare is undone and the old mode's service restarted.
     */
    #[test]
    fn a_gone_window_thread_undoes_prepare() {
        let mut h = Harness::new(false);
        h.window = WindowThread::stopped();
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        let error = h.switch(&mut managed, "developer_mode").unwrap_err();
        assert!(format!("{error:#}").contains("the window thread is gone"));
        assert!(!h.fs.has_function("smoo", "ncm.usb0"));
        assert_eq!(h.functions(), vec!["ffs.smoo"]);
        assert!(h.fs.is_bound("smoo"));
        assert!(h.services.calls().is_empty());

        let mut h = Harness::new(true);
        h.window = WindowThread::stopped();
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.switch(&mut managed, "charging_only").unwrap_err();
        assert_eq!(h.functions(), vec!["ffs.smoo", "ncm.usb0"]);
        assert!(h.fs.is_bound("smoo"));
        assert_eq!(
            h.services.calls(),
            vec![
                "stop usb-signaller-developer-mode",
                "start usb-signaller-developer-mode"
            ]
        );
    }

    /* The state file must give the scripts back exactly what was written */
    #[test]
    fn state_values_round_trip_through_shell_quoting() {
        for value in ["it's", "two words", r"back\slash", "'", "", r"\'", "a''b"] {
            let quoted = shell_quote(value);
            assert_eq!(shell_unquote(&quoted), value, "{quoted}");
            /* And a shell reads the same value */
            let output = std::process::Command::new("sh")
                .args(["-c", &format!("printf %s {quoted}")])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(output.stdout).unwrap(), value, "{quoted}");
        }
    }

    #[test]
    fn leaving_mtp_stops_its_daemon_after_the_rebind() {
        let h = Harness::new(false);
        h.fs.write_udc("smoo", UNBIND).unwrap();
        h.fs.mkdir_function("smoo", "ffs.mtp").unwrap();
        h.fs.link("smoo", "c.1", "ffs.mtp").unwrap();
        h.fs.set_ffs_ready("smoo", "ffs.mtp", true);
        h.fs.write_udc("smoo", "udc0").unwrap();
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        assert_eq!(managed.mode, UDCMode::MTP);

        h.switch(&mut managed, "developer_mode").unwrap();
        assert_eq!(h.functions(), vec!["ffs.smoo", "ncm.usb0"]);
        assert_eq!(
            h.services.calls(),
            vec![
                "stop usb-signaller-mtp-mode",
                "umount /dev/mtp",
                "start usb-signaller-developer-mode"
            ]
        );
    }

    #[test]
    fn a_non_ready_pin_is_refused_before_the_bus_is_touched() {
        let h = Harness::new(true);
        let mut managed = adopt(&h.fs, &h.fixture.sys);
        h.fs.set_ffs_ready("smoo", "ffs.smoo", false);
        h.fs.clear_ops();
        let error = h.switch(&mut managed, "charging_only").unwrap_err();
        assert_eq!(error.to_string(), "pinned function ffs.smoo is not ready");
        assert!(writes(&h.fs.ops()).is_empty());
    }

    /*
     * After every transaction, however it ended: the gadget is bound (once
     * its UDC is present), every pin is linked, and while the gadget was
     * unbound only the window made calls, all of them window operations.
     */
    fn assert_invariants(h: &Harness, context: &str) {
        let ops = h.fs.ops();
        h.fs.add_udc("udc0");
        assert!(h.fs.is_bound("smoo"), "{context}: not bound; ops {ops:#?}");
        assert!(
            h.functions().contains(&"ffs.smoo".to_string()),
            "{context}: pin unlinked"
        );
        assert!(
            h.fs.has_function("smoo", "ffs.smoo"),
            "{context}: pin removed"
        );
        for record in &ops {
            if let FakeOp::Unlink(_, _, link) | FakeOp::Rmdir(_, link) = &record.op {
                assert_ne!(link, "ffs.smoo", "{context}: touched the pin");
            }
            if record.window {
                assert!(
                    matches!(
                        record.op,
                        FakeOp::OpenUdc(..)
                            | FakeOp::ReadUdc(..)
                            | FakeOp::WriteUdc(..)
                            | FakeOp::Unlink(..)
                            | FakeOp::Link { .. }
                            | FakeOp::FfsReady(..)
                    ),
                    "{context}: {record:?} in the window"
                );
            }
        }
        /*
         * Between the window's unbind and its successful bind, nothing else
         * ran: no other configfs call and no mode service call (services
         * are logged in the same numbered log).
         */
        let first = ops
            .iter()
            .position(|r| r.window && r.op == FakeOp::WriteUdc("smoo".into(), UNBIND.into()));
        let last = ops.iter().rposition(|r| {
            r.window && r.errno.is_none() && matches!(&r.op, FakeOp::WriteUdc(_, v) if v != UNBIND)
        });
        if let (Some(first), Some(last)) = (first, last) {
            for record in &ops[first..=last] {
                assert!(record.window, "{context}: {record:?} ran while unbound");
            }
        }
    }

    /*
     * Mode services of a transaction that started in 'initial', aimed at
     * 'target' and left the gadget in 'now':
     *
     * - no service starts before the window has ended;
     * - only the service of the mode the gadget is in afterwards starts, so
     *   a failed rung never starts the target's service unless the gadget
     *   ended up in the target mode anyway;
     * - when no service call failed, exactly that service runs afterwards,
     *   which after an untouched window means the old one again.
     */
    fn assert_services(h: &Harness, context: &str, initial: &UDCMode, now: &UDCMode, ending: &str) {
        let ops = h.fs.ops();
        let window_end = ops.iter().rposition(|r| r.window);
        let expected: BTreeSet<String> = mode_service(now).map(String::from).into_iter().collect();
        let mut running: BTreeSet<String> = mode_service(initial)
            .map(String::from)
            .into_iter()
            .collect();
        let mut failed = false;
        let mut last = None;
        for (index, record) in ops.iter().enumerate() {
            let FakeOp::Service(call) = &record.op else {
                continue;
            };
            if record.errno.is_some() {
                failed = true;
                continue;
            }
            last = Some(call.clone());
            if let Some(service) = call.strip_prefix("start ") {
                assert!(
                    window_end.is_none_or(|end| index > end),
                    "{context}: {call} before the window ended"
                );
                assert_eq!(
                    Some(service),
                    mode_service(now),
                    "{context}: {call}, but the gadget is in {now:?}"
                );
                running.insert(service.to_string());
            } else if let Some(service) = call.strip_prefix("stop ") {
                running.remove(service);
            }
        }
        if !failed {
            assert_eq!(running, expected, "{context}: services {ops:#?}");
        }
        if ending == "untouched"
            && let Some(old) = mode_service(initial)
        {
            assert_eq!(last, Some(format!("start {old}")), "{context}");
        }
    }

    type Fault = (&'static str, fn(&FakeConfigFs, usize));

    fn faults() -> Vec<Fault> {
        return vec![
            ("EBUSY", |fs, n| fs.fail_op(n, libc::EBUSY)),
            ("EINVAL", |fs, n| fs.fail_op(n, libc::EINVAL)),
            /* Someone else removes ncm.usb0 while the gadget is unbound: our unlink gets ENOENT */
            ("concurrent unlinker", |fs, n| {
                fs.before_op(n, |s: &mut FakeState| {
                    if s.gadgets["smoo"].udc_name.is_none() {
                        let _ = s.unlink("smoo", "c.1", "ncm.usb0");
                    }
                })
            }),
            ("EIO", |fs, n| fs.fail_op(n, libc::EIO)),
            ("concurrent binder", |fs, n| {
                fs.before_op(n, |s: &mut FakeState| {
                    let _ = s.bind("smoo", "udc0");
                })
            }),
            ("UDC vanishes", |fs, n| {
                fs.before_op(n, |s: &mut FakeState| {
                    if let Some(Some(gadget)) = s.udcs.remove("udc0") {
                        s.gadgets.get_mut(&gadget).unwrap().bound = false;
                    }
                });
                fs.on_pause(|s: &mut FakeState, pauses| {
                    if pauses == 3 && !s.udcs.contains_key("udc0") {
                        s.udcs.insert("udc0".into(), None);
                    }
                });
            }),
        ];
    }

    /* Inject every fault before every call of every switch */
    #[test]
    fn faults_at_every_op_keep_the_gadget_bound_with_its_pins() {
        let scenarios: [(bool, &str); 4] = [
            (true, "charging_only"),
            (false, "developer_mode"),
            (false, "tethering_mode"),
            (true, "developer_mode"),
        ];
        let mut runs = 0;
        let mut endings: BTreeMap<&str, usize> = BTreeMap::new();
        for (with_ncm, mode) in scenarios {
            /* Count the calls of a clean run */
            let h = Harness::new(with_ncm);
            let mut managed = adopt(&h.fs, &h.fixture.sys);
            h.fs.clear_ops();
            h.switch(&mut managed, mode).unwrap();
            let total = h.fs.ops().len();

            for (name, inject) in faults() {
                for n in 0..total + 2 {
                    let h = Harness::new(with_ncm);
                    let mut managed = adopt(&h.fs, &h.fixture.sys);
                    let initial = managed.mode.clone();
                    h.fs.clear_ops();
                    inject(&h.fs, n);
                    let result = h.switch(&mut managed, mode);
                    let context =
                        format!("{mode} from ncm={with_ncm}, {name} at op {n}: {result:?}");
                    let ending = match &result {
                        Ok(_) => "target",
                        Err(err) if err.to_string().ends_with("(Previous)") => "previous",
                        Err(err) if err.to_string().ends_with("(PinsOnly)") => "pins only",
                        Err(err) if err.to_string().ends_with("(RecoveredByOther)") => {
                            "recovered by other"
                        }
                        Err(err) if err.to_string().ends_with("nothing changed") => "untouched",
                        Err(err) if err.to_string().contains("service failed") => "service failed",
                        Err(_) => "refused before the window",
                    };
                    assert_services(&h, &context, &initial, &managed.mode, ending);
                    assert_invariants(&h, &context);
                    *endings.entry(ending).or_default() += 1;
                    if result.is_ok() {
                        let expected: Vec<String> = match mode {
                            "charging_only" => vec!["ffs.smoo".into()],
                            _ => vec!["ffs.smoo".into(), "ncm.usb0".into()],
                        };
                        assert_eq!(h.functions(), expected, "{context}");
                    }
                    runs += 1;
                }
            }
        }
        assert!(runs > 100, "only {runs} runs");
        /* Every rung of the ladder was reached */
        for ending in [
            "target",
            "previous",
            "pins only",
            "recovered by other",
            "untouched",
            "service failed",
            "refused before the window",
        ] {
            assert!(
                endings.contains_key(ending),
                "never ended {ending}: {endings:?}"
            );
        }
        println!("{runs} runs: {endings:?}");
    }
}
