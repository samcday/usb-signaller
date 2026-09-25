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
#![allow(clippy::needless_return)]
#![allow(clippy::never_loop)]
#![allow(clippy::upper_case_acronyms)]
#![allow(clippy::too_many_arguments)]

use anyhow::Result;
use std::process;
use std::sync::Arc;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::LocalSet;
use zbus::object_server::SignalEmitter;

mod adopt;
mod configfs;
mod configuration;
mod dbus;
mod gadget;
mod monitor;
mod plan;
mod policy;
mod service;
mod sysfs;
mod sysroot;
mod udc;
mod urs;
mod utils;
mod window;

use crate::adopt::plan_report;
use crate::configfs::SysConfigFs;
use crate::configuration::Configuration;
use crate::dbus::{Daemon, UsbModedDBus, create_usbmoded_connection};
use crate::monitor::monitor_usb_events;
use crate::sysroot::SysRoot;
use crate::udc::{UDC, discover_udcs};
use crate::urs::{URS, discover_urss};

const USAGE: &str = "Usage: usb-signaller [--print-config | --plan <mode>]";

/*
 * A small, fixed runtime: while a gadget is adopted, all memory stays
 * locked, including every worker thread's stack.
 */
fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .thread_stack_size(1024 * 1024)
        .enable_all()
        .build()?;
    return runtime.block_on(run());
}

async fn run() -> Result<()> {
    let mut print_config = false;
    let mut plan_mode: Option<String> = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--print-config" => print_config = true,
            "--plan" => {
                let Some(mode) = arguments.next() else {
                    eprintln!("❌ --plan needs a mode");
                    eprintln!("{USAGE}");
                    process::exit(2);
                };
                plan_mode = Some(mode);
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => {
                eprintln!("❌ Unknown argument: {argument}");
                eprintln!("{USAGE}");
                process::exit(2);
            }
        }
    }

    /* Print the merged configuration and the file that set each key, without touching D-Bus or USB */
    if print_config {
        let config = Configuration::load_quietly();
        print!("{}", config.render());
        if config.is_broken() {
            process::exit(1);
        }
        return Ok(());
    }

    /* Print what set_mode would do, from live configfs, without writing anything */
    if let Some(mode) = plan_mode {
        let config = Configuration::load_quietly();
        let sys = SysRoot::default();
        let (report, ok) = plan_report(&config, &SysConfigFs::new(sys.clone()), &sys, &mode);
        print!("{report}");
        if !ok {
            process::exit(1);
        }
        return Ok(());
    }

    /*
     * Handle SIGTERM and SIGINT from here on, before anything is adopted
     * or the default mode is applied. Until the select! below, a signal is
     * only queued: a stop or restart during startup waits for the startup
     * transaction, instead of killing the process between an unbind and
     * the rebind that follows it.
     */
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    /* Configuration is read once, every consumer shares this snapshot */
    let config = Arc::new(Configuration::load());

    let sys = SysRoot::default();
    let mut has_hardware: bool = false;

    println!("ℹ️  Pre-flight checks");

    /* USB Role Switcher hardware detection */
    println!("🔍 Discovering URSs");
    for name in &discover_urss(&sys) {
        if let Ok(urs) = URS::load(&sys, name) {
            println!(" - Name: {}", urs.name);
            println!("   Role: {:?}", urs.role);
            if let Some(udc) = urs.udc {
                println!("\t  UDC: {}", udc.name);
            }

            has_hardware = true;
        }
    }

    /* USB Device Controller hardware detection */
    println!("🔍 Discovering UDCs");
    for name in &discover_udcs(&sys) {
        let udc = UDC::load(&sys, name)?;
        println!(" - Name: {}", udc.name);
        println!("   Enabled: {}", udc.enabled);
        println!("   Mode: {:?}", udc.mode);
        if udc.gadget.is_none()
            && let Some(name) = &udc.bound_gadget
        {
            println!("   Gadget: {name} (unreadable)");
        }
        if let Some(gadget) = udc.gadget {
            println!("   Gadget: {}", gadget.name);
            println!(
                "     Vendor: {} ({})",
                gadget.manufacturer, gadget.id_vendor
            );
            println!("     Product: {} ({})", gadget.product, gadget.id_product);
            println!("     Serialnumber: {}", gadget.serialnumber);
            println!("     Functions:");
            for function in &gadget.functions {
                println!("       - {}", function.name);
            }
            println!("     Configurations:");
            for config in &gadget.configs {
                println!("       - {} ({})", config.name, config.configuration);
            }
        }

        has_hardware = true;
    }

    /* Operating without URS or UDC is impossible, exit */
    if !has_hardware {
        eprintln!("❌ No USB Device Controller (UDC) or USB Role Switcher (URS) available.");
        eprintln!(
            "ℹ️  Verify if your device has the necessary hardware and kernel drivers available."
        );
        process::exit(1);
    }

    /* Spawns the window thread, before any memory is locked */
    let daemon = Daemon::new(config.clone(), sys)?;

    /* Adopt declared gadgets before the default mode is applied; no bus operation */
    println!("🔍 Looking for gadgets to adopt");
    daemon.core.lock().await.refresh_adoption();

    println!("ℹ️  Running DBus server");
    /* Create DBus server */
    let connection = create_usbmoded_connection(daemon.clone()).await?;
    /* Startup and shutdown go through the same instance, and lock, as D-Bus calls */
    let dbus = UsbModedDBus::new(daemon);

    /* Apply default mode if needed */
    if config.is_broken() {
        eprintln!("❌ Configuration is broken, not applying a default mode");
    } else if let Some(default_mode) = config.default_mode() {
        println!("ℹ️  Applying default mode: {default_mode}");
        let emitter = SignalEmitter::new(&connection.clone(), "/com/meego/usb_moded")?;
        if let Err(error) = dbus.set_mode(default_mode, emitter).await {
            eprintln!("⚠️  Failed to set default mode: {error:?}");
        };
    } else {
        println!("ℹ️  No default mode configured");
    }

    /* Spawn udev monitor as background task */
    let local = LocalSet::new();
    local
        .run_until(async move {
            let shutdown_connection = &connection.clone();
            tokio::task::spawn_local(async move {
                println!("ℹ️  Running udev monitor");
                if let Err(error) = monitor_usb_events(connection.clone()).await {
                    eprintln!("⚠️  Failed to monitor udev events: {error:?}");
                }
            });

            /* Gracefull shutdown, also for signals queued during startup */
            tokio::select! {
                _ = sigterm.recv() => println!("ℹ️  Received SIGTERM"),
                _ = sigint.recv()  => println!("ℹ️  Received SIGINT (Ctrl+C)"),
            }

            /* Clean up */
            println!("ℹ️  Cleaning up!");
            let emitter =
                SignalEmitter::new(&shutdown_connection.clone(), "/com/meego/usb_moded").unwrap();
            if let Err(error) = dbus.shutdown(emitter).await {
                eprintln!("⚠️  Failed to clean up before shutdown: {error:?}");
            };
        })
        .await;

    println!("👋 Bye!");
    return Ok(());
}
