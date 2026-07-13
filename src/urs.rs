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

use crate::sysfs::{sysfs_read, sysfs_write};
use crate::udc::UDC;
use crate::utils::dir_entries;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const USB_ROLE_PATH: &str = "usb_role";
const DEVICE_PATH: &str = "device";
const ROLE_NODE: &str = "role";
const UDC_PATH: &str = "udc";

#[derive(Debug)]
pub struct URS {
    pub name: String,
    pub role: URSRole,
    pub udc: Option<UDC>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum URSRole {
    Host,
    Device,
    None,
    Unknown,
}

impl URSRole {
    fn from_sysfs(value: &str) -> Self {
        match value {
            "host" => Self::Host,
            "device" => Self::Device,
            "none" => Self::None,
            _ => Self::Unknown,
        }
    }

    fn as_sysfs(&self) -> Option<&'static str> {
        match self {
            Self::Host => Some("host"),
            Self::Device => Some("device"),
            Self::None => Some("none"),
            Self::Unknown => None,
        }
    }
}

pub fn discover_urss() -> Vec<String> {
    let mut urss: Vec<String> = vec![];

    for entry in dir_entries(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH)) {
        urss.push(entry);
    }

    return urss;
}

impl URS {
    fn role_path(switch_name: &str) -> PathBuf {
        PathBuf::from(SYSFS_CLASS_BASE_PATH)
            .join(USB_ROLE_PATH)
            .join(switch_name)
            .join(ROLE_NODE)
    }

    fn udc_path(switch_name: &str) -> PathBuf {
        PathBuf::from(SYSFS_CLASS_BASE_PATH)
            .join(USB_ROLE_PATH)
            .join(switch_name)
            .join(DEVICE_PATH)
            .join(UDC_PATH)
    }

    pub(crate) fn read_role(switch_name: &str) -> Result<URSRole, Box<dyn std::error::Error>> {
        Ok(URSRole::from_sysfs(&sysfs_read(Self::role_path(
            switch_name,
        ))?))
    }

    pub(crate) fn has_udc(switch_name: &str) -> bool {
        !dir_entries(Self::udc_path(switch_name)).is_empty()
    }

    fn wait_for_role(
        switch_name: &str,
        expected_role: &URSRole,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Some(expected_value) = expected_role.as_sysfs() else {
            return Err("Cannot wait for an unknown USB role".into());
        };

        for _ in 0..40 {
            thread::sleep(Duration::from_millis(250));
            let actual_value = sysfs_read(Self::role_path(switch_name))?;
            if URSRole::from_sysfs(&actual_value) == *expected_role {
                println!("Role activated: {expected_value}");
                return Ok(());
            }
        }

        Err(format!(
            "Switching USB role failed, URS '{switch_name}' did not report '{expected_value}' role after 10s"
        )
        .into())
    }

    /// Set one specific USB role switch to the requested kernel role.
    ///
    /// `None` is a valid role-switch state and may be used as either the
    /// current or target role. `Unknown` is never written: callers must wait
    /// until the kernel reports a recognized state before requesting a
    /// transition.
    pub fn set_role(switch_name: &str, role: &URSRole) -> Result<Self, Box<dyn std::error::Error>> {
        let Some(target_value) = role.as_sysfs() else {
            return Err(format!("Cannot set URS '{switch_name}' to an unknown USB role").into());
        };

        println!("Setting USB role for {switch_name}: {role:?}");

        let current = Self::load(switch_name)?;
        if current.role == *role {
            println!("URS '{switch_name}' is already in {target_value} mode");
            return Ok(current);
        }

        if current.role == URSRole::Unknown {
            return Err(
                format!("Cannot change URS '{switch_name}' from an unknown USB role").into(),
            );
        }

        println!(
            "Switching URS '{switch_name}' from {:?} to {role:?}",
            current.role
        );
        sysfs_write(Self::role_path(switch_name), target_value)?;
        Self::wait_for_role(switch_name, role)?;

        let updated = Self::load(switch_name)?;
        if updated.role != *role {
            return Err(format!(
                "URS '{switch_name}' changed role after reporting {target_value}: now {:?}",
                updated.role
            )
            .into());
        }

        Ok(updated)
    }

    pub fn load(switcher_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut udc: Option<UDC> = None;

        /* Read current role */
        let role = Self::read_role(switcher_name)?;

        /* Load UDC in Device role associated with USB Role Switcher, UHCs are not loaded since they are not devices on its own */
        if role == URSRole::Device {
            for entry in dir_entries(Self::udc_path(switcher_name)) {
                udc = UDC::load(&entry).ok();
                break;
            }
        }

        Ok(Self {
            name: switcher_name.to_string(),
            role,
            udc,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::URSRole;

    #[test]
    fn parses_kernel_roles() {
        assert_eq!(URSRole::from_sysfs("host"), URSRole::Host);
        assert_eq!(URSRole::from_sysfs("device"), URSRole::Device);
        assert_eq!(URSRole::from_sysfs("none"), URSRole::None);
    }

    #[test]
    fn preserves_unknown_role_as_a_safety_state() {
        assert_eq!(URSRole::from_sysfs("source"), URSRole::Unknown);
        assert_eq!(URSRole::Unknown.as_sysfs(), None);
    }
}
