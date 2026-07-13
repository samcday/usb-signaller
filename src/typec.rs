/*
 * usb-signaller: replacement for usb-moded on mainline Linux Mobile devices
 * Copyright (C) 2026 usb-signaller Authors
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published
 * by the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

use std::path::{Path, PathBuf};

use crate::sysfs::sysfs_read;
use crate::urs::{URS, URSRole, discover_urss};
use crate::utils::dir_entries;

const TYPEC_CLASS_PATH: &str = "/sys/class/typec";
const DATA_ROLE_NODE: &str = "data_role";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CableState {
    Detached,
    Host,
    DevicePending,
    DeviceReady,
    Conflict,
}

fn selected_value(value: &str) -> Option<&str> {
    if let Some(start) = value.find('[')
        && let Some(end) = value[start + 1..].find(']')
    {
        return Some(&value[start + 1..start + 1 + end]);
    }

    let mut values = value.split_whitespace();
    let selected = values.next()?;
    if values.next().is_none() {
        return Some(selected);
    }

    None
}

fn parse_data_role(value: &str) -> Option<URSRole> {
    match selected_value(value) {
        Some("host") => Some(URSRole::Host),
        Some("device") => Some(URSRole::Device),
        _ => None,
    }
}

fn discover_ports(base_path: &Path) -> Vec<String> {
    dir_entries(base_path.to_path_buf())
        .into_iter()
        .filter(|name| base_path.join(name).join(DATA_ROLE_NODE).exists())
        .collect()
}

fn classify(
    partner_present: bool,
    typec_role: Option<URSRole>,
    controller_role: URSRole,
    has_udc: bool,
) -> CableState {
    if !partner_present {
        return CableState::Detached;
    }

    match (typec_role, controller_role) {
        (Some(URSRole::Host), URSRole::Host) => CableState::Host,
        (Some(URSRole::Device), URSRole::Device) if has_udc => CableState::DeviceReady,
        (Some(URSRole::Device), URSRole::Device | URSRole::None) => CableState::DevicePending,
        _ => CableState::Conflict,
    }
}

fn observe_at(base_path: &Path) -> Result<CableState, Box<dyn std::error::Error>> {
    let ports = discover_ports(base_path);
    if ports.len() != 1 {
        return Err(format!(
            "Automatic DRD requires exactly one Type-C port, found {}",
            ports.len()
        )
        .into());
    }

    let port_name = &ports[0];
    let partner_path = base_path.join(format!("{port_name}-partner"));
    if !partner_path.exists() {
        return Ok(CableState::Detached);
    }

    let data_role = sysfs_read(base_path.join(port_name).join(DATA_ROLE_NODE))?;
    let typec_role = parse_data_role(&data_role);

    /* Partner removal precedes the controller's return to its default role. */
    if !partner_path.exists() {
        return Ok(CableState::Detached);
    }

    let switch_names = discover_urss();
    if switch_names.len() != 1 {
        return Err(format!(
            "Automatic DRD requires exactly one USB role switch, found {}",
            switch_names.len()
        )
        .into());
    }

    let controller_role = URS::read_role(&switch_names[0])?;
    Ok(classify(
        true,
        typec_role,
        controller_role,
        URS::has_udc(&switch_names[0]),
    ))
}

pub fn observe() -> Result<CableState, Box<dyn std::error::Error>> {
    observe_at(&PathBuf::from(TYPEC_CLASS_PATH))
}

pub fn available() -> bool {
    !discover_ports(&PathBuf::from(TYPEC_CLASS_PATH)).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_bracketed_value() {
        assert_eq!(selected_value("host [device]"), Some("device"));
        assert_eq!(selected_value("[host] device"), Some("host"));
        assert_eq!(selected_value("[dual] source sink"), Some("dual"));
    }

    #[test]
    fn selected_single_value() {
        assert_eq!(selected_value("device"), Some("device"));
        assert_eq!(selected_value("host device"), None);
    }

    #[test]
    fn parses_data_roles() {
        assert_eq!(parse_data_role("host [device]"), Some(URSRole::Device));
        assert_eq!(parse_data_role("[host] device"), Some(URSRole::Host));
        assert_eq!(parse_data_role("none"), None);
    }

    #[test]
    fn classifies_only_agreed_steady_roles() {
        assert_eq!(
            classify(false, Some(URSRole::Device), URSRole::Device, true),
            CableState::Detached
        );
        assert_eq!(
            classify(true, Some(URSRole::Host), URSRole::Host, false),
            CableState::Host
        );
        assert_eq!(
            classify(true, Some(URSRole::Device), URSRole::Device, true),
            CableState::DeviceReady
        );
        assert_eq!(
            classify(true, Some(URSRole::Device), URSRole::Device, false),
            CableState::DevicePending
        );
        assert_eq!(
            classify(true, Some(URSRole::Host), URSRole::Device, true),
            CableState::Conflict
        );
    }
}
