/*
   This example is a WIP demo of the "Crossroads" module, successor of the "Tree" module.

   This example creates a D-Bus server with the following functionality:
   It registers the "com.example.dbustest" name, creates a "/hello" object path,
   which has an "com.example.dbustest" interface.

   The interface has a "Hello" method (which takes no arguments and returns a string),
   and a "HelloHappened" signal (with a string argument) which is sent every time
   someone calls the "Hello" method.

   When you run this example, you can test it with this command:
       dbus-send --print-reply --dest=com.example.dbustest /hello com.example.dbustest.Hello string:MyName

   You should see output like this:
       method return time=1667227809.834235 sender=:1.1620 -> destination=:1.1628 serial=7 reply_serial=2
       string "Hello MyName! This API has been used 3 times."
*/
use dbus::blocking::Connection;
use dbus_crossroads::{Crossroads, Context};
use std::error::Error;
use std::string::String;
use std::process;

mod gadget;
mod sysfs;
mod udc;
mod urs;
mod service;

/*use gadget::ConfigFsGadget;*/
use udc::discover_udcs;
use urs::discover_urss;
use crate::urs::URS;
use crate::udc::UDC;
use crate::udc::UDCMode;
use crate::urs::URSRole;

struct UsbSignaller {}

fn run_dbus_server() -> Result<(), Box<dyn std::error::Error>> {
    /* Remain compatible with usb-moded by emulating its DBus interface */
    let connection = Connection::new_system()?;
    connection.request_name("com.meego.usb_moded", false, true, false)?;
    let mut crossroads = Crossroads::new();

    let iface_token = crossroads.register("com.meego.usb_moded", |iface| {
        let event_signal = iface.signal::<(String,), _>("sig_usb_event_ind", ("event",)).msg_fn();

        /*
         * set_mode
         * Set the active USB mode by providing one of the modes returned by get_modes.
         * @param mode: the mode to activate
         * @return mode: the new activated mode
         */
        iface.method("set_mode",
            ("mode",),
            ("mode",),
            move |ctx: &mut Context, _data: &mut UsbSignaller, (mode,): (String,)| {
                println!("ℹ️  DBus: set_mode({})", mode);

                /* Netboot mode may never be interrupted */
                if mode == "netboot_mode" {
                    println!("Netboot mode cannot be changed");
                    return Ok((mode,)); // Return the original mode directly
                }

                /* USB Role Switcher */
                for name in discover_urss().iter() {
                    if URS::load(name).is_ok() {
                        let role: URSRole;

                        match mode.as_str() {
                            "host_mode" => { role = URSRole::Host },
                            _ => { role = URSRole::Device }
                        }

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
                let target_mode = match mode.as_str() {
                    "developer_mode" => UDCMode::Developer,
                    "tethering_mode" => UDCMode::Tethering,
                    "charging_only" => UDCMode::Charging,
                    "mtp_ffs_mode" => UDCMode::MTP,
                    "aoa_ffs_mode" => UDCMode::Accessory,
                    _ => {
                        eprintln!("Cannot set mode {}", mode);
                        return Ok(("unknown".to_string(),)); // Or handle error appropriately
                    }
                };

                /* Emity new mode to all listeners */
                let signal_msg = event_signal(ctx.path(), &(mode,));
                ctx.push_msg(signal_msg);


                /* Apply the mode to discovered UDCs */
                for name in discover_udcs().iter() {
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
                            let return_str = match target_mode {
                                UDCMode::Developer => "developer_mode".to_string(),
                                UDCMode::Tethering => "tethering_mode".to_string(),
                                UDCMode::Charging => "charging_only".to_string(),
                                UDCMode::MTP => "mtp_ffs_mode".to_string(),
                                UDCMode::Accessory => "aoa_ffs_mode".to_string(),
                                _ => todo!(),
                            };

                            /* Trigger show dialog */
                            let signal_msg = event_signal(ctx.path(), &(String::from("mode_requested_show_dialog"),));
                            ctx.push_msg(signal_msg);

                            return Ok((return_str,));
                        } else {
                            eprintln!("UDC reconfiguring failed: {:?}", result);
                        }
                    }
                }

                let return_str = match target_mode {
                    UDCMode::Developer => "developer_mode".to_string(),
                    UDCMode::Tethering => "tethering_mode".to_string(),
                    UDCMode::Charging => "charging_only".to_string(),
                    UDCMode::MTP => "mtp_ffs_mode".to_string(),
                    UDCMode::Accessory => "aoa_ffs_mode".to_string(),
                    UDCMode::Netboot => "netboot_mode".to_string(),
                    UDCMode::Unknown => "unknown_mode".to_string()
                };

                /* Trigger show dialog */
                let signal_msg = event_signal(ctx.path(), &(String::from("mode_requested_show_dialog"),));
                ctx.push_msg(signal_msg);

                return Ok((return_str,));
            }
        );

        /*
         * mode_request
         * Get the current active USB mode.
         * @return mode: the current active mode
         */
        iface.method("mode_request",
            (),
            ("mode",), 
            move |_ctx: &mut Context, _data: &mut UsbSignaller, ()| {
                println!("ℹ️  DBus: mode_request()");
                /* Search for USB Role Switcher */
                for name in discover_urss().iter() {
                    println!("Found URS: {}", name);
                    if let Ok(urs) = URS::load(name) {
                        let role = urs.role;

                        println!("Loaded URS: {}", urs.name);
                        println!("URS: {:?}", role);

                        match role {
                            /* Host role has no additional modes */
                            URSRole::Host => return Ok(("host_mode",)),
                            /* Load UDC associated with URS in device role */
                            URSRole::Device => {
                                println!("URC UDC: {:?}", urs.udc);
                                if let Some(udc) = urs.udc {
                                    let mode = udc.mode;
                                    println!("URS Device UDC: {:?}", mode);
                                    match mode {
                                       UDCMode::Developer => return Ok(("developer_mode",)),
                                       UDCMode::Tethering => return Ok(("tethering_mode",)),
                                       UDCMode::Netboot => return Ok(("netboot_mode",)),
                                       UDCMode::Charging => return Ok(("charging_only",)),
                                       UDCMode::MTP => return Ok(("mtp_ffs_mode",)),
                                       UDCMode::Accessory => return Ok(("aoa_ffs_mode",)),
                                       UDCMode::Unknown => return Ok(("unknown_mode",))
                                    }
                                }
                            }
                            URSRole::Unknown => {
                                eprintln!("Unknown USB role, cannot proceed");
                                return Ok(("unknown", ))
                            }
                        }
                    }
                }

                /* No USB Role Switcher available, fallback to UDC only */
                for name in discover_udcs().iter() {
                    println!("Found UDC: {}", name);
                    if let Ok(udc) = UDC::load(name) {
                        let mode = udc.mode;

                        match mode {
                            UDCMode::Developer => return Ok(("developer_mode",)),
                            UDCMode::Tethering => return Ok(("tethering_mode",)),
                            UDCMode::Netboot => return Ok(("netboot_mode",)),
                            UDCMode::Charging => return Ok(("charging_only",)),
                            UDCMode::MTP => return Ok(("mtp_ffs_mode",)),
                            UDCMode::Accessory => return Ok(("aoa_ffs_mode",)),
                            UDCMode::Unknown => return Ok(("unknown_mode",))
                        }
                    }
                }

                /* Pre-flight checks enforces that the necessary hardware is present */
                unreachable!("⚠️  No USB Device Controler (UDC) or USB Role Switcher (URS) available!");
            }
        );

        /*
         * get_modes
         * Get the list of supported USB modes.
         * @return modes: a string with all supported modes, separated by ','
         */
        iface.method("get_modes",
            (),
            ("modes",), 
            move |_ctx: &mut Context, _data: &mut UsbSignaller, ()| {
                println!("ℹ️  DBus: get_modes()");

                /* 
                 * Netboot mode is never available for users.
                 * Unknown and disconnected modes are internal modes.
                 */
                let mut available_modes = String::from("developer_mode,tethering_mode,charging_only,mtp_ffs_mode");

                /* USB Role Switcher is required for host mode */
                for name in discover_urss().iter() {
                    if URS::load(name).is_ok() {
                        available_modes.push_str(",host_mode");
                        break;
                    }
                }

                Ok((available_modes.clone(),))
            }
        );
    });

    crossroads.insert("/com/meego/usb_moded",
        &[iface_token],
        UsbSignaller {}
    );

    /* Serve DBus clients as server forever */
    crossroads.serve(&connection)?;
    unreachable!()
}

// https://github.com/sailfishos/usb-moded/blob/master/src/com.meego.usb_moded.xml

fn main() -> Result<(), Box<dyn Error>> {
    let mut has_hardware: bool = false;

    println!("ℹ️  Pre-flight checks");

    /* USB Role Switcher hardware detection */
    println!("🔍 Discovering URSs");
    for name in discover_urss().iter() {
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
    for name in discover_udcs().iter() {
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
            for function in gadget.functions.iter() {
                println!("       - {}", function.name);
            }
            println!("     Configurations:");
            for config in gadget.configs.iter() {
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
