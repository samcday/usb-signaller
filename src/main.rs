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
use std::fs::File;
use std::io::Read;
use serde::Deserialize;

mod gadget;
mod sysfs;
mod udc;

/*use gadget::ConfigFsGadget;*/
use gadget::discover_gadgets;
use udc::discover_udcs;
use gadget::ConfigFsGadget;
use crate::udc::UDC;

#[derive(Deserialize)]
struct ModeToml {
    gadget: GadgetToml,
    name: String
}

#[derive(Deserialize)]
struct GadgetToml {
    configuration: String,
    function: String
}

struct UsbModedNg {
    active_mode: String,
    available_modes: String
}

fn mode_config_read(path: &str) -> Result<ModeToml, Box<dyn std::error::Error>> {
    let mut file = File::open(path)?;
    let mut contents = String::new();

    file.read_to_string(&mut contents)?;
    let mode_config: ModeToml = toml::from_str(&contents.trim())?;

    return Ok(mode_config);
}

// https://www.kernel.org/doc/html/latest/usb/gadget_configfs.html
/*fn read_usb_gadget() -> Result<String, Box<dyn std::error::Error>> {
    let mut enabled_function = String::from("unknown");
    let udc = sysfs_read("/sys/kernel/config/usb_gadget/g1/UDC");
    let id_vendor = sysfs_read("/sys/kernel/config/usb_gadget/g1/idVendor");
    let id_product = sysfs_read("/sys/kernel/config/usb_gadget/g1/idProduct");
    let manufacturer = sysfs_read("/sys/kernel/config/usb_gadget/g1/strings/0x409/manufacturer");
    let product = sysfs_read("/sys/kernel/config/usb_gadget/g1/strings/0x409/product");
    let serialnumber = sysfs_read("/sys/kernel/config/usb_gadget/g1/strings/0x409/serialnumber");
    let configuration = sysfs_read("/sys/kernel/config/usb_gadget/g1/configs/c.1/strings/0x409/configuration");

    println!("Gadget functions:");
    for entry in read_dir("/sys/kernel/config/usb_gadget/g1/functions")? {
        if let Some(function) = entry?.path().file_name() {
            let mut config_path = PathBuf::from("/sys/kernel/config/usb_gadget/g1/configs/c.1/");
            config_path.push(function);
            if config_path.exists() {
                println!("\t[x] {}", function.display().to_string());
                enabled_function = function.display().to_string();
            
            } else {
                println!("\t[ ] {}", function.display().to_string());
            }
        }
    }

    println!("Gadget configuration:");
    println!("\tUDC: {}", udc?);
    println!("\tVendor ID: {}", id_vendor?);
    println!("\tProduct ID: {}", id_product?);
    println!("\tManufacturer: {}", manufacturer?);
    println!("\tProduct: {}", product?);
    println!("\tSerialnumber: {}", serialnumber?);
    println!("\tConfiguration: {}", configuration?);

    Ok(enabled_function)
}*/

fn run_dbus_server() -> Result<(), Box<dyn std::error::Error>> {
    /* Remain compatible with usb-moded by emulating its DBus interface */
    let connection = Connection::new_session()?;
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
            move |ctx: &mut Context, data: &mut UsbModedNg, (mode,): (String,)| {
                /* Set new active mode */
                data.active_mode = mode.to_string();

                /* Emity new mode to all listeners */
                let signal_msg = event_signal(ctx.path(), &(mode,));
                ctx.push_msg(signal_msg);

                Ok((data.active_mode.clone(),))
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
            move |_ctx: &mut Context, data: &mut UsbModedNg, ()| {
                Ok((data.active_mode.clone(),))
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
            move |_ctx: &mut Context, data: &mut UsbModedNg, ()| {
                Ok((data.available_modes.clone(),))
            }
        );
    });

    crossroads.insert("/com/meego/usb_moded",
        &[iface_token],
        UsbModedNg {
            active_mode: String::from("undefined"),
            available_modes: String::from("mode1,mode2,mode3")
        }
    );

    /* Serve DBus clients as server forever */
    crossroads.serve(&connection)?;
    unreachable!()
}

// https://github.com/sailfishos/usb-moded/blob/master/src/com.meego.usb_moded.xml

fn main() -> Result<(), Box<dyn Error>> {
    let _mode = mode_config_read("mode.toml")?;
    println!("Discovering UDCs");
    for name in discover_udcs().iter() {
        let udc = UDC::load(name)?;
        println!("\t- Name: {}", udc.name);
        println!("\t  Enabled: {}", udc.enabled);
        println!("\t  Mode: {:?}", udc.mode);
        println!("\t  Gadget: {:?}", udc.gadget);
    }
    println!("Reading gadget");

    println!("Creating gadget");
    let _new_gadget = ConfigFsGadget::create("usb-signaller-a", 0x123, 0x456, "test-manufacturer", "test-product", "serial123456789", "ncm.usb0", "Test configuration")?;
    let _delete = ConfigFsGadget::delete("usb-signaller-a")?;

    for gadget in discover_gadgets().iter() {
        println!("GADGET:");
        println!("UDC: {}", gadget.udc);
        println!("Enabled: {}", gadget.enabled);
        println!("Vendor ID: {}", gadget.id_vendor);
        println!("Product ID: {}", gadget.id_product);
        println!("Product: {}", gadget.product);
        println!("Manufacturer: {}", gadget.manufacturer);
        println!("Serialnumber: {}", gadget.serialnumber);
        println!("Configurations: {}", gadget.configs.len());
        for configuration in &gadget.configs {
            println!("\t- Name: {}", configuration.name);
            println!("\t  Configuration: {}", configuration.configuration);
            println!("\t  Functions: {}", configuration.functions.len());
            for function in &configuration.functions {
                println!("\t\t- {}", function.name);
            }
        }
        println!("Functions: {}", gadget.functions.len());
        for function in &gadget.functions {
            println!("\t- {}", function.name);
        }
    }

    /*let enabled_function = read_usb_gadget()?;
    if mode.gadget.function == enabled_function {
        println!("Mode matched based on function: {}", mode.name);
    }*/
    return run_dbus_server();
}
