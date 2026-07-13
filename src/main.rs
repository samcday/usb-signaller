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

use std::env;
use std::error::Error;
use std::process;
use std::string::String;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, connection};
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::object_server::SignalEmitter;

mod gadget;
mod service;
mod sysfs;
mod typec;
mod udc;
mod urs;
mod utils;

use crate::typec::CableState;
use crate::udc::{UDC, UDCMode, discover_udcs};
use crate::urs::{URS, URSRole, discover_urss};

const DBUS_NAME: &str = "com.meego.usb_moded";
const DBUS_PATH: &str = "/com/meego/usb_moded";
const AUTO_MODE_ENV: &str = "USB_SIGNALLER_AUTO_MODE";
const AUTO_POLL_INTERVAL: Duration = Duration::from_millis(500);
const AUTO_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const AUTO_RECONCILE_INTERVAL: Duration = Duration::from_secs(10);

static TRANSITION_LOCK: Mutex<()> = Mutex::new(());

struct UsbSignaller {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManualRoleAction {
    FollowNegotiated,
    SwitchController,
}

impl UsbSignaller {
    async fn emit_usb_event(emitter: &SignalEmitter<'_>, event: &str) {
        if let Err(error) = emitter.sig_usb_event_ind(event).await {
            eprintln!("Failed to emit DBus signal: {error}");
        }
    }
}

fn udcmode_to_string(mode: &UDCMode) -> &'static str {
    match mode {
        UDCMode::Developer => "developer_mode",
        UDCMode::Tethering => "tethering_mode",
        UDCMode::Charging => "charging_only",
        UDCMode::MTP => "mtp_ffs_mode",
        UDCMode::Accessory => "aoa_ffs_mode",
        UDCMode::Netboot => "netboot_mode",
        UDCMode::Unknown => "unknown_mode",
    }
}

fn string_to_udcmode(mode: &str) -> Result<UDCMode, Box<dyn std::error::Error>> {
    match mode {
        "developer_mode" => Ok(UDCMode::Developer),
        "tethering_mode" => Ok(UDCMode::Tethering),
        "charging_only" => Ok(UDCMode::Charging),
        "mtp_ffs_mode" => Ok(UDCMode::MTP),
        "aoa_ffs_mode" => Ok(UDCMode::Accessory),
        "netboot_mode" => Ok(UDCMode::Netboot),
        _ => Err(format!("Unsupported USB mode: {mode}").into()),
    }
}

fn single_role_switch() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let names = discover_urss();
    match names.len() {
        0 => Ok(None),
        1 => Ok(names.into_iter().next()),
        count => Err(format!("Expected at most one USB role switch, found {count}").into()),
    }
}

fn wait_for_single_udc() -> Result<String, Box<dyn std::error::Error>> {
    for _ in 0..40 {
        let names = discover_udcs();
        match names.len() {
            0 => thread::sleep(Duration::from_millis(50)),
            1 => return Ok(names[0].clone()),
            count => {
                return Err(format!("Expected exactly one UDC, found {count}").into());
            }
        }
    }

    Err("No USB Device Controller became available".into())
}

fn manual_role_action(
    target_role: URSRole,
    cable_state: Option<CableState>,
) -> Result<ManualRoleAction, Box<dyn std::error::Error>> {
    match (target_role, cable_state) {
        (URSRole::Host, Some(CableState::Host))
        | (URSRole::Device, Some(CableState::DeviceReady)) => {
            Ok(ManualRoleAction::FollowNegotiated)
        }
        (URSRole::Device, Some(CableState::Detached)) | (URSRole::Host | URSRole::Device, None) => {
            Ok(ManualRoleAction::SwitchController)
        }
        (URSRole::Host, Some(CableState::Detached)) => {
            Err("Cannot enter Type-C host mode without a negotiated sink partner".into())
        }
        (URSRole::Host, Some(state)) | (URSRole::Device, Some(state)) => {
            Err(format!("Requested role conflicts with negotiated Type-C state {state:?}").into())
        }
        (URSRole::None | URSRole::Unknown, _) => {
            Err("None and Unknown are not selectable USB data roles".into())
        }
    }
}

fn observed_typec_state() -> Result<Option<CableState>, Box<dyn std::error::Error>> {
    match typec::observe() {
        Ok(state) => Ok(Some(state)),
        Err(error) if typec::available() => {
            Err(format!("Cannot safely resolve the Type-C port: {error}").into())
        }
        Err(_) => Ok(None),
    }
}

fn apply_device_mode_locked(
    target_mode: &UDCMode,
    switch_controller_role: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    if matches!(
        target_mode,
        UDCMode::Unknown | UDCMode::Netboot | UDCMode::Accessory
    ) {
        return Err(format!("USB mode cannot be selected: {target_mode:?}").into());
    }

    if switch_controller_role && let Some(name) = single_role_switch()? {
        let urs = URS::set_role(&name, &URSRole::Device)?;
        if urs.role != URSRole::Device {
            return Err(format!("URS '{}' did not enter device role", urs.name).into());
        }
    }

    let udc_name = wait_for_single_udc()?;
    let udc = UDC::load(&udc_name)?;
    let updated = UDC::set_mode(udc, target_mode.clone())?;
    if updated.mode != *target_mode {
        return Err(format!(
            "UDC '{}' reports {:?} after requesting {target_mode:?}",
            updated.name, updated.mode
        )
        .into());
    }

    println!("UDC reconfigured:");
    println!("  Name: {}", updated.name);
    println!("  Enabled: {}", updated.enabled);
    println!("  Mode: {:?}", updated.mode);
    if let Some(gadget) = updated.gadget {
        println!("  Gadget: {}", gadget.name);
    }

    Ok(udcmode_to_string(target_mode).to_string())
}

fn apply_manual_mode(mode: &str) -> Result<String, Box<dyn std::error::Error>> {
    let _guard = TRANSITION_LOCK
        .lock()
        .map_err(|_| "USB transition lock is poisoned")?;

    if mode_request_locked() == "netboot_mode" {
        return Err("Netboot mode cannot be changed".into());
    }

    if mode == "host_mode" {
        let role_action = manual_role_action(URSRole::Host, observed_typec_state()?)?;
        UDC::cleanup_owned_gadgets()?;

        if role_action == ManualRoleAction::FollowNegotiated {
            return Ok("host_mode".to_string());
        }

        let Some(name) = single_role_switch()? else {
            return Err("No USB role switch is available for host mode".into());
        };

        let urs = URS::set_role(&name, &URSRole::Host)?;
        if urs.role != URSRole::Host {
            return Err(format!("URS '{}' did not enter host role", urs.name).into());
        }
        return Ok("host_mode".to_string());
    }

    let target_mode = string_to_udcmode(mode)?;
    let role_action = manual_role_action(URSRole::Device, observed_typec_state()?)?;
    apply_device_mode_locked(
        &target_mode,
        role_action == ManualRoleAction::SwitchController,
    )
}

fn mode_request_locked() -> String {
    for name in &discover_urss() {
        if let Ok(urs) = URS::load(name) {
            println!("Loaded URS: {} ({:?})", urs.name, urs.role);
            match urs.role {
                URSRole::Host => return "host_mode".to_string(),
                URSRole::Device => {
                    if let Some(udc) = urs.udc {
                        println!("URS Device UDC: {:?}", udc.mode);
                        return udcmode_to_string(&udc.mode).to_string();
                    }
                }
                URSRole::None => return "disconnected".to_string(),
                URSRole::Unknown => return "unknown_mode".to_string(),
            }
        }
    }

    for name in &discover_udcs() {
        if let Ok(udc) = UDC::load(name) {
            return udcmode_to_string(&udc.mode).to_string();
        }
    }

    "unknown_mode".to_string()
}

fn mode_request() -> String {
    let Ok(_guard) = TRANSITION_LOCK.lock() else {
        return "unknown_mode".to_string();
    };
    mode_request_locked()
}

fn apply_automatic_state(
    state: CableState,
    device_mode: &UDCMode,
) -> Result<String, Box<dyn std::error::Error>> {
    let _guard = TRANSITION_LOCK
        .lock()
        .map_err(|_| "USB transition lock is poisoned")?;

    match state {
        CableState::DeviceReady => apply_device_mode_locked(device_mode, false),
        CableState::Host => {
            UDC::cleanup_owned_gadgets()?;
            Ok("host_mode".to_string())
        }
        CableState::Detached | CableState::DevicePending | CableState::Conflict => {
            UDC::cleanup_owned_gadgets()?;
            Ok("charging_only".to_string())
        }
    }
}

fn automatic_reconcile_due(
    observed: CableState,
    handled: Option<CableState>,
    health_check_due: bool,
) -> bool {
    handled != Some(observed) || health_check_due
}

fn automatic_state_matches_reported_mode(
    observed: CableState,
    device_mode: &UDCMode,
    reported_mode: &str,
) -> bool {
    match observed {
        CableState::DeviceReady => reported_mode == udcmode_to_string(device_mode),
        CableState::Host => reported_mode == "host_mode",
        CableState::Detached | CableState::DevicePending | CableState::Conflict => {
            matches!(reported_mode, "charging_only" | "disconnected")
        }
    }
}

fn emit_blocking_usb_event(connection: &Connection, event: &str) {
    if let Err(error) = connection.emit_signal(
        None::<&str>,
        DBUS_PATH,
        DBUS_NAME,
        "sig_usb_event_ind",
        &event,
    ) {
        eprintln!("Failed to emit automatic DBus signal: {error}");
    }
}

fn start_auto_mode(connection: Connection, device_mode: UDCMode) {
    thread::Builder::new()
        .name("usb-signaller-drd".to_string())
        .spawn(move || {
            println!(
                "ℹ️  Automatic DRD enabled; negotiated device role uses {}",
                udcmode_to_string(&device_mode)
            );

            let mut candidate = None;
            let mut stable_samples = 0_u8;
            let mut handled = None;
            let mut retry_after = Instant::now();
            let mut reconcile_after = Instant::now();
            let mut last_observation_error = None;

            loop {
                match typec::observe() {
                    Ok(observed) => {
                        last_observation_error = None;
                        if candidate == Some(observed) {
                            stable_samples = stable_samples.saturating_add(1);
                        } else {
                            println!("Type-C cable state: {observed:?}");
                            candidate = Some(observed);
                            stable_samples = 1;
                            retry_after = Instant::now();
                            reconcile_after = Instant::now();
                        }

                        let required_samples = if observed == CableState::DeviceReady {
                            2
                        } else {
                            1
                        };

                        let now = Instant::now();
                        if stable_samples >= required_samples
                            && automatic_reconcile_due(
                                observed,
                                handled,
                                now >= reconcile_after,
                            )
                            && now >= retry_after
                        {
                            let state_changed = handled != Some(observed);
                            let previous_mode = mode_request();
                            let mode_changed = !automatic_state_matches_reported_mode(
                                observed,
                                &device_mode,
                                &previous_mode,
                            );
                            match apply_automatic_state(observed, &device_mode) {
                                Ok(actual_mode) => {
                                    println!(
                                        "Automatic DRD reconciled {observed:?} as {actual_mode}"
                                    );
                                    if state_changed || mode_changed {
                                        emit_blocking_usb_event(&connection, &actual_mode);
                                    }
                                    handled = Some(observed);
                                    reconcile_after =
                                        Instant::now() + AUTO_RECONCILE_INTERVAL;
                                }
                                Err(error) => {
                                    eprintln!(
                                        "Automatic DRD reconciliation for {observed:?} failed: {error}"
                                    );
                                    retry_after = Instant::now() + AUTO_RETRY_INTERVAL;
                                }
                            }
                        }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if last_observation_error.as_deref() != Some(message.as_str()) {
                            eprintln!("Automatic DRD observation failed: {message}");
                            last_observation_error = Some(message);
                        }
                        candidate = None;
                        stable_samples = 0;
                        handled = None;
                    }
                }

                thread::sleep(AUTO_POLL_INTERVAL);
            }
        })
        .expect("failed to start automatic DRD thread");
}

#[interface(name = "com.meego.usb_moded", spawn = false)]
impl UsbSignaller {
    #[zbus(name = "set_mode", out_args("mode"))]
    async fn set_mode(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        mode: String,
    ) -> String {
        println!("ℹ️  DBus: set_mode({mode})");
        let transition = apply_manual_mode(&mode).map_err(|error| error.to_string());
        match transition {
            Ok(actual_mode) => {
                Self::emit_usb_event(&emitter, &actual_mode).await;
                if actual_mode != "host_mode" {
                    Self::emit_usb_event(&emitter, "mode_requested_show_dialog").await;
                }
                actual_mode
            }
            Err(error) => {
                eprintln!("USB mode transition to '{mode}' failed: {error}");
                mode_request()
            }
        }
    }

    #[zbus(name = "mode_request", out_args("mode"))]
    fn dbus_mode_request(&self) -> String {
        println!("ℹ️  DBus: mode_request()");
        mode_request()
    }

    #[zbus(name = "get_modes", out_args("modes"))]
    fn get_modes(&self) -> String {
        println!("ℹ️  DBus: get_modes()");
        let mut available_modes =
            String::from("developer_mode,tethering_mode,charging_only,mtp_ffs_mode");

        if !discover_urss().is_empty() {
            available_modes.push_str(",host_mode");
        }

        available_modes
    }

    #[zbus(signal, name = "sig_usb_event_ind")]
    async fn sig_usb_event_ind(emitter: &SignalEmitter<'_>, event: &str) -> zbus::Result<()>;
}

fn configured_auto_mode() -> Result<Option<UDCMode>, Box<dyn std::error::Error>> {
    let Some(value) = env::var_os(AUTO_MODE_ENV) else {
        return Ok(None);
    };
    let value = value
        .into_string()
        .map_err(|_| format!("{AUTO_MODE_ENV} is not valid UTF-8"))?;
    let mode = string_to_udcmode(&value)?;
    if matches!(
        mode,
        UDCMode::Accessory | UDCMode::Netboot | UDCMode::Unknown
    ) {
        return Err(format!("{AUTO_MODE_ENV} cannot select {value}").into());
    }
    Ok(Some(mode))
}

fn run_dbus_server(auto_mode: Option<UDCMode>) -> Result<(), Box<dyn std::error::Error>> {
    let connection = connection::Builder::system()?
        .serve_at(DBUS_PATH, UsbSignaller {})?
        .build()?;

    connection.request_name_with_flags(DBUS_NAME, RequestNameFlags::ReplaceExisting.into())?;

    if let Some(mode) = auto_mode {
        start_auto_mode(connection.clone(), mode);
    }

    loop {
        thread::park();
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut has_hardware = false;

    println!("ℹ️  Pre-flight checks");
    println!("🔍 Discovering URSs");
    for name in &discover_urss() {
        let urs = URS::load(name)?;
        println!(" - Name: {}", urs.name);
        println!("   Role: {:?}", urs.role);
        if let Some(udc) = urs.udc {
            println!("   UDC: {}", udc.name);
        }
        has_hardware = true;
    }

    println!("🔍 Discovering UDCs");
    for name in &discover_udcs() {
        let udc = UDC::load(name)?;
        println!(" - Name: {}", udc.name);
        println!("   Enabled: {}", udc.enabled);
        println!("   Mode: {:?}", udc.mode);
        if let Some(gadget) = udc.gadget {
            println!("   Gadget: {}", gadget.name);
            println!("     Bound: {} ({})", gadget.enabled, gadget.udc);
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
                for function in &config.functions {
                    println!("         - {}", function.name);
                }
            }
        }
        has_hardware = true;
    }

    if !has_hardware {
        eprintln!("No USB Device Controller (UDC) or USB Role Switcher (URS) available.");
        eprintln!("Verify if your device has the necessary hardware and kernel drivers available.");
        process::exit(1);
    }

    let auto_mode = configured_auto_mode()?;
    println!("ℹ️  Running DBus server");
    run_dbus_server(auto_mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_modes() {
        assert_eq!(
            string_to_udcmode("tethering_mode").unwrap(),
            UDCMode::Tethering
        );
        assert_eq!(string_to_udcmode("netboot_mode").unwrap(), UDCMode::Netboot);
        assert!(string_to_udcmode("host_mode").is_err());
        assert!(string_to_udcmode("bogus").is_err());
    }

    #[test]
    fn automatic_states_get_periodic_health_reconciliation() {
        assert!(automatic_reconcile_due(
            CableState::DeviceReady,
            None,
            false
        ));
        assert!(!automatic_reconcile_due(
            CableState::DeviceReady,
            Some(CableState::DeviceReady),
            false
        ));
        assert!(automatic_reconcile_due(
            CableState::DeviceReady,
            Some(CableState::DeviceReady),
            true
        ));
        assert!(automatic_reconcile_due(
            CableState::Detached,
            Some(CableState::Detached),
            true
        ));
    }

    #[test]
    fn periodic_noop_reconciliation_does_not_look_like_a_mode_change() {
        assert!(automatic_state_matches_reported_mode(
            CableState::DeviceReady,
            &UDCMode::Developer,
            "developer_mode"
        ));
        assert!(!automatic_state_matches_reported_mode(
            CableState::DeviceReady,
            &UDCMode::Developer,
            "tethering_mode"
        ));
        assert!(automatic_state_matches_reported_mode(
            CableState::Host,
            &UDCMode::Developer,
            "host_mode"
        ));
        assert!(automatic_state_matches_reported_mode(
            CableState::Detached,
            &UDCMode::Developer,
            "disconnected"
        ));
        assert!(automatic_state_matches_reported_mode(
            CableState::Detached,
            &UDCMode::Developer,
            "charging_only"
        ));
        assert!(!automatic_state_matches_reported_mode(
            CableState::Detached,
            &UDCMode::Developer,
            "developer_mode"
        ));
    }

    #[test]
    fn manual_role_requests_never_contradict_typec() {
        assert_eq!(
            manual_role_action(URSRole::Host, Some(CableState::Host)).unwrap(),
            ManualRoleAction::FollowNegotiated
        );
        assert_eq!(
            manual_role_action(URSRole::Device, Some(CableState::DeviceReady)).unwrap(),
            ManualRoleAction::FollowNegotiated
        );
        assert_eq!(
            manual_role_action(URSRole::Device, Some(CableState::Detached)).unwrap(),
            ManualRoleAction::SwitchController
        );
        assert!(manual_role_action(URSRole::Host, Some(CableState::DeviceReady)).is_err());
        assert!(manual_role_action(URSRole::Device, Some(CableState::Host)).is_err());
        assert!(manual_role_action(URSRole::Host, Some(CableState::Detached)).is_err());
    }
}
