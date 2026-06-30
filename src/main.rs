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

use dbus::blocking::Connection;
use dbus_crossroads::{Context, Crossroads};
use std::error::Error;
use std::process;
use std::string::String;

mod gadget;
mod service;
mod sysfs;
mod udc;
mod urs;
mod utils;

use crate::udc::UDC;
use crate::udc::UDCMode;
use crate::urs::URS;
use crate::urs::URSRole;
use udc::discover_udcs;
use urs::discover_urss;

struct UsbSignaller {}

fn udcmode_to_string(mode: UDCMode) -> &'static str {
    let result = match mode {
        UDCMode::Developer => "developer_mode",
        UDCMode::Tethering => "tethering_mode",
        UDCMode::Charging => "charging_only",
        UDCMode::MTP => "mtp_ffs_mode",
        UDCMode::Accessory => "aoa_ffs_mode",
        UDCMode::Netboot => "netboot_mode",
        UDCMode::Unknown => "unknown_mode",
    };

    if mode == UDCMode::Unknown {
        eprintln!("Unknown UDC Mode!");
    }

    return result;
}

fn string_to_udcmode(mode: &str) -> UDCMode {
    let result = match mode {
        "developer_mode" => UDCMode::Developer,
        "tethering_mode" => UDCMode::Tethering,
        "charging_only" => UDCMode::Charging,
        "mtp_ffs_mode" => UDCMode::MTP,
        "aoa_ffs_mode" => UDCMode::Accessory,
        "netboot_mode" => UDCMode::Accessory,
        "unknown_mode" => UDCMode::Unknown,
        _ => UDCMode::Unknown,
    };

    if result == UDCMode::Unknown {
        eprintln!("Unknown UDC Mode!");
    }

    return result;
}

fn run_dbus_server() -> Result<(), Box<dyn std::error::Error>> {
    /* Remain compatible with usb-moded by emulating its DBus interface */
    let connection = Connection::new_system()?;
    connection.request_name("com.meego.usb_moded", false, true, false)?;
    let mut crossroads = Crossroads::new();

    let iface_token = crossroads.register("com.meego.usb_moded", |iface| {
        let event_signal = iface
            .signal::<(String,), _>("sig_usb_event_ind", ("event",))
            .msg_fn();

        /*
         * set_mode
         * Set the active USB mode by providing one of the modes returned by get_modes.
         * @param mode: the mode to activate
         * @return mode: the new activated mode
         */
        iface.method(
            "set_mode",
            ("mode",),
            ("mode",),
            move |ctx: &mut Context, _data: &mut UsbSignaller, (mode,): (String,)| {
                println!("ℹ️  DBus: set_mode({mode})");

                /* Netboot mode may never be interrupted */
                if mode == "netboot_mode" {
                    println!("Netboot mode cannot be changed");
                    return Ok((mode,)); // Return the original mode directly
                }

                /* USB Role Switcher */
                for name in &discover_urss() {
                    if URS::load(name).is_ok() {
                        let role = match mode.as_str() {
                            "host_mode" => URSRole::Host,
                            _ => URSRole::Device,
                        };

                        /* Configure role */
                        if let Ok(urs) = URS::set_role(&role) {
                            println!("URS reconfigured:");
                            println!("  Name: {}", urs.name);
                            println!("  Role: {:?}", urs.role);
                            if let Some(udc) = urs.udc {
                                println!("  UDC: {}", udc.name);
                            }
                        }

                        /* Host role doesn't require any UDC configuration, return here */
                        if role == URSRole::Host {
                            /* Emity new mode to all listeners */
                            let signal_msg = event_signal(ctx.path(), &(mode,));
                            ctx.push_msg(signal_msg);

                            return Ok(("host_mode".to_string(),)); // Or handle error appropriately
                        }
                    }
                }

                /* Role is device, process UDC */
                /* Determine the target mode enum before moving 'mode' */
                let target_mode = string_to_udcmode(mode.as_str());

                /* Emity new mode to all listeners */
                let signal_msg = event_signal(ctx.path(), &(mode,));
                ctx.push_msg(signal_msg);

                /* Apply the mode to discovered UDCs */
                for name in &discover_udcs() {
                    if let Ok(udc) = UDC::load(name) {
                        let result = UDC::set_mode(udc, target_mode.clone());
                        if let Ok(udc) = result {
                            println!("UDC reconfigured:");
                            println!("  Name: {}", udc.name);
                            println!("  Enabled: {}", udc.enabled);
                            println!("  Mode: {:?}", udc.mode);
                            if let Some(gadget) = udc.gadget {
                                println!("  Gadget: {}", gadget.name);
                            }
                            let return_str = udcmode_to_string(target_mode);

                            /* Trigger show dialog */
                            let signal_msg = event_signal(
                                ctx.path(),
                                &(String::from("mode_requested_show_dialog"),),
                            );
                            ctx.push_msg(signal_msg);

                            return Ok((return_str.to_string(),));
                        } else {
                            eprintln!("UDC reconfiguring failed: {result:?}");
                        }
                    }
                }

                let return_str = udcmode_to_string(target_mode);

                /* Trigger show dialog */
                let signal_msg =
                    event_signal(ctx.path(), &(String::from("mode_requested_show_dialog"),));
                ctx.push_msg(signal_msg);

                return Ok((return_str.to_string(),));
            },
        );

        /*
         * mode_request
         * Get the current active USB mode.
         * @return mode: the current active mode
         */
        iface.method(
            "mode_request",
            (),
            ("mode",),
            move |_ctx: &mut Context, _data: &mut UsbSignaller, ()| {
                println!("ℹ️  DBus: mode_request()");
                /* Search for USB Role Switcher */
                for name in &discover_urss() {
                    if let Ok(urs) = URS::load(name) {
                        let role = urs.role;
                        println!("Loaded URS: {} ({:?})", urs.name, role);

                        match role {
                            /* Host role has no additional modes */
                            URSRole::Host => return Ok(("host_mode",)),
                            /* Load UDC associated with URS in device role */
                            URSRole::Device => {
                                if let Some(udc) = urs.udc {
                                    let mode = udc.mode;
                                    println!("URS Device UDC: {mode:?}");
                                    return Ok((udcmode_to_string(mode),));
                                } else {
                                    eprintln!("URS Device has no UDC assigned");
                                }
                            }
                            URSRole::Unknown => {
                                eprintln!("Unknown USB role, cannot proceed");
                                return Ok(("unknown",));
                            }
                        }
                    }
                }

                /* No USB Role Switcher available, fallback to UDC only */
                for name in &discover_udcs() {
                    println!("Found UDC: {name}");
                    if let Ok(udc) = UDC::load(name) {
                        let mode = udc.mode;
                        return Ok((udcmode_to_string(mode),));
                    }
                }

                /* Pre-flight checks enforces that the necessary hardware is present */
                unreachable!(
                    "⚠️  No USB Device Controler (UDC) or USB Role Switcher (URS) available!"
                );
            },
        );

        /*
         * get_modes
         * Get the list of supported USB modes.
         * @return modes: a string with all supported modes, separated by ','
         */
        iface.method(
            "get_modes",
            (),
            ("modes",),
            move |_ctx: &mut Context, _data: &mut UsbSignaller, ()| {
                println!("ℹ️  DBus: get_modes()");

                /*
                 * Netboot mode is never available for users.
                 * Unknown and disconnected modes are internal modes.
                 */
                let mut available_modes =
                    String::from("developer_mode,tethering_mode,charging_only,mtp_ffs_mode");

                /* USB Role Switcher is required for host mode */
                for name in &discover_urss() {
                    if URS::load(name).is_ok() {
                        available_modes.push_str(",host_mode");
                        break;
                    }
                }

                Ok((available_modes.clone(),))
            },
        );
    });

    crossroads.insert("/com/meego/usb_moded", &[iface_token], UsbSignaller {});

    /* Serve DBus clients as server forever */
    crossroads.serve(&connection)?;
    unreachable!()
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut has_hardware: bool = false;

    println!("ℹ️  Pre-flight checks");

    /* USB Role Switcher hardware detection */
    println!("🔍 Discovering URSs");
    for name in &discover_urss() {
        let urs = URS::load(name)?;
        println!(" - Name: {}", urs.name);
        println!("   Role: {:?}", urs.role);
        if let Some(udc) = urs.udc {
            println!("\t  UDC: {}", udc.name);
        }

        has_hardware = true;
    }

    /* USB Device Controller hardware detection */
    println!("🔍 Discovering UDCs");
    for name in &discover_udcs() {
        let udc = UDC::load(name)?;
        println!(" - Name: {}", udc.name);
        println!("   Enabled: {}", udc.enabled);
        println!("   Mode: {:?}", udc.mode);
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
        eprintln!("No USB Device Controller (UDC) or USB Role Switcher (URS) available.");
        eprintln!("Verify if your device has the necessary hardware and kernel drivers available.");
        process::exit(1);
    }

    println!("ℹ️  Running DBus server");
    return run_dbus_server();
}
