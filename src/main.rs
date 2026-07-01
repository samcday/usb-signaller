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

use std::error::Error;
use std::process;
use std::string::String;
use zbus::blocking::connection;
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::object_server::SignalEmitter;

mod gadget;
mod sysfs;
mod udc;
mod urs;
mod service;
mod utils;

use crate::udc::UDC;
use crate::udc::UDCMode;
use crate::urs::URS;
use crate::urs::URSRole;
use udc::discover_udcs;
use urs::discover_urss;

struct UsbSignaller {}

impl UsbSignaller {
    async fn emit_usb_event(emitter: &SignalEmitter<'_>, event: &str) {
        if let Err(error) = emitter.sig_usb_event_ind(event).await {
            eprintln!("Failed to emit DBus signal: {error}");
        }
    }
}

fn udcmode_to_string(mode: UDCMode) -> &'static str {
    let result = match mode {
        UDCMode::Developer => "developer_mode",
        UDCMode::Tethering => "tethering_mode",
        UDCMode::Charging => "charging_only",
        UDCMode::MTP => "mtp_ffs_mode",
        UDCMode::Accessory => "aoa_ffs_mode",
        UDCMode::Netboot => "netboot_mode",
        UDCMode::Unknown => "unknown_mode"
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

#[interface(name = "com.meego.usb_moded", spawn = false)]
impl UsbSignaller {
    /*
     * set_mode
     * Set the active USB mode by providing one of the modes returned by get_modes.
     * @param mode: the mode to activate
     * @return mode: the new activated mode
     */
    #[zbus(name = "set_mode", out_args("mode"))]
    async fn set_mode(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        mode: String,
    ) -> String {
        println!("ℹ️  DBus: set_mode({mode})");

        /* Netboot mode may never be interrupted */
        if mode == "netboot_mode" {
            println!("Netboot mode cannot be changed");
            return mode; // Return the original mode directly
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
                    /* Emit new mode to all listeners */
                    Self::emit_usb_event(&emitter, &mode).await;

                    return "host_mode".to_string(); // Or handle error appropriately
                }
            }
        }

        /* Role is device, process UDC */
        /* Determine the target mode enum before moving 'mode' */
        let target_mode = string_to_udcmode(mode.as_str());

        /* Emit new mode to all listeners */
        Self::emit_usb_event(&emitter, &mode).await;

        /* Apply the mode to discovered UDCs */
        for name in &discover_udcs() {
            let return_str = {
                let Ok(udc) = UDC::load(name) else {
                    continue;
                };

                let udc = match UDC::set_mode(udc, target_mode.clone()) {
                    Ok(udc) => udc,
                    Err(error) => {
                        eprintln!("UDC reconfiguring failed: {error:?}");
                        continue;
                    }
                };

                println!("UDC reconfigured:");
                println!("  Name: {}", udc.name);
                println!("  Enabled: {}", udc.enabled);
                println!("  Mode: {:?}", udc.mode);
                if let Some(gadget) = udc.gadget {
                    println!("  Gadget: {}", gadget.name);
                }
                udcmode_to_string(target_mode).to_string()
            };

            /* Trigger show dialog */
            Self::emit_usb_event(&emitter, "mode_requested_show_dialog").await;

            return return_str;
        }

        let return_str = udcmode_to_string(target_mode);

        /* Trigger show dialog */
        Self::emit_usb_event(&emitter, "mode_requested_show_dialog").await;

        return return_str.to_string();
    }

    /*
     * mode_request
     * Get the current active USB mode.
     * @return mode: the current active mode
     */
    #[zbus(name = "mode_request", out_args("mode"))]
    fn mode_request(&self) -> String {
        println!("ℹ️  DBus: mode_request()");
        /* Search for USB Role Switcher */
        for name in &discover_urss() {
            if let Ok(urs) = URS::load(name) {
                let role = urs.role;
                println!("Loaded URS: {} ({:?})", urs.name, role);

                match role {
                    /* Host role has no additional modes */
                    URSRole::Host => return "host_mode".to_string(),
                    /* Load UDC associated with URS in device role */
                    URSRole::Device => {
                        if let Some(udc) = urs.udc {
                            let mode = udc.mode;
                            println!("URS Device UDC: {mode:?}");
                            return udcmode_to_string(mode).to_string();
                        } else {
                            eprintln!("URS Device has no UDC assigned");
                        }
                    }
                    URSRole::Unknown => {
                        eprintln!("Unknown USB role, cannot proceed");
                        return "unknown".to_string();
                    }
                }
            }
        }

        /* No USB Role Switcher available, fallback to UDC only */
        for name in &discover_udcs() {
            println!("Found UDC: {name}");
            if let Ok(udc) = UDC::load(name) {
                let mode = udc.mode;
                return udcmode_to_string(mode).to_string();
            }
        }

        /* Pre-flight checks enforces that the necessary hardware is present */
        unreachable!("⚠️  No USB Device Controler (UDC) or USB Role Switcher (URS) available!");
    }

    /*
     * get_modes
     * Get the list of supported USB modes.
     * @return modes: a string with all supported modes, separated by ','
     */
    #[zbus(name = "get_modes", out_args("modes"))]
    fn get_modes(&self) -> String {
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

        available_modes
    }

    #[zbus(signal, name = "sig_usb_event_ind")]
    async fn sig_usb_event_ind(emitter: &SignalEmitter<'_>, event: &str) -> zbus::Result<()>;
}

fn run_dbus_server() -> Result<(), Box<dyn std::error::Error>> {
    /* Remain compatible with usb-moded by emulating its DBus interface */
    let connection = connection::Builder::system()?
        .serve_at("/com/meego/usb_moded", UsbSignaller {})?
        .build()?;

    connection.request_name_with_flags(
        "com.meego.usb_moded",
        RequestNameFlags::ReplaceExisting.into(),
    )?;

    /* Serve DBus clients as server forever */
    loop {
        std::thread::park();
    }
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
            println!("     Vendor: {} ({})", gadget.manufacturer, gadget.id_vendor);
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
