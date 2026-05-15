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

mod gadget;
mod sysfs;
mod udc;
mod service;

/*use gadget::ConfigFsGadget;*/
use udc::discover_udcs;
use crate::udc::UDC;
use crate::udc::UDCMode;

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
                println!("DBus: set_mode");

                /* Netboot mode may never be interrupted */
                if mode == "netboot" {
                    return Ok((mode,)); // Return the original mode directly
                }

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
                // Now we can safely move 'mode' into the signal because we already used it
                let signal_msg = event_signal(ctx.path(), &(mode,));
                ctx.push_msg(signal_msg);


                /* Apply the mode to discovered UDCs */
                for name in discover_udcs().iter() {
                    if let Ok(udc) = UDC::load(name) {
                        let result = UDC::set_mode(udc, target_mode.clone());
                        if let Ok(udc) = result {
                            println!("UDC reconfigured:");
                            println!("\t- Name: {}", udc.name);
                            println!("\t  Enabled: {}", udc.enabled);
                            println!("\t  Mode: {:?}", udc.mode);
                            if let Some(gadget) = udc.gadget {
                                println!("\t  Gadget: {}", gadget.name);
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
                    _ => todo!(),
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
                println!("DBus: mode_request");
                for name in discover_udcs().iter() {
                    if let Ok(udc) = UDC::load(name) {
                        let mode = udc.mode;

                        match mode {
                           UDCMode::Developer => return Ok(("developer_mode",)) ,
                           UDCMode::Tethering => return Ok(("tethering_mode",)) ,
                           UDCMode::Netboot => return Ok(("netboot_mode",)) ,
                           UDCMode::Charging => return Ok(("charging_only",)) ,
                           UDCMode::MTP => return Ok(("mtp_ffs_mode",)) ,
                           UDCMode::Accessory => return Ok(("aoa_ffs_mode",)) ,
                           _ => return Ok(("unknown",)) ,
                        }
                    }
                }

                // TODO: handle error
                Ok(("unknown", ))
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
                println!("DBus: get_modes");

                /* 
                 * Netboot mode is never available for users.
                 * Unknown and disconnected modes are internal modes.
                 */
                let available_modes = String::from("developer_mode,tethering_mode,charging_only,mtp_ffs_mode");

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
    println!("Discovering UDCs");
    for name in discover_udcs().iter() {
        let udc = UDC::load(name)?;
        println!("\t- Name: {}", udc.name);
        println!("\t  Enabled: {}", udc.enabled);
        println!("\t  Mode: {:?}", udc.mode);
        if let Some(gadget) = udc.gadget {
            println!("\t  Gadget: {}", gadget.name);
            println!("\t\t  Vendor: {} ({})", gadget.manufacturer, gadget.id_vendor);
            println!("\t\t  Product: {} ({})", gadget.product, gadget.id_product);
            println!("\t\t  Serialnumber: {}", gadget.serialnumber);
            println!("\t\t  Functions:");
            for function in gadget.functions.iter() {
                println!("\t\t\t- {}", function.name);
            }
            println!("\t\t  Configurations:");
            for config in gadget.configs.iter() {
                println!("\t\t\t- {} ({})", config.name, config.configuration);
            }
        }
    }

    return run_dbus_server();
}
