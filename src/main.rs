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

struct UsbModedNg {
    active_mode: String,
    available_modes: String
}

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
    return run_dbus_server();
}
