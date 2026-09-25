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

use crate::configuration::is_owned_gadget;
use crate::gadget::{ConfigFsGadget, discover_gadgets};
use crate::sysfs::{sysfs_read, sysfs_write};
use crate::sysroot::SysRoot;
use crate::udc::UDC;
use crate::utils::dir_entries;
use std::thread;
use std::time::Duration;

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

#[derive(Debug, Clone, PartialEq)]
pub enum URSRole {
    Host,
    Device,
    Unknown,
}

pub fn discover_urss(sys: &SysRoot) -> Vec<String> {
    let mut urss: Vec<String> = vec![];

    for entry in dir_entries(sys.class(USB_ROLE_PATH)) {
        urss.push(entry);
    }

    return urss;
}

impl URS {
    fn wait_for_role(sys: &SysRoot, switch_name: &str, role: &str) -> anyhow::Result<()> {
        for _n in 1..30 {
            thread::sleep(Duration::from_millis(100));
            let value = sysfs_read(sys.class(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE))?;
            if value == role {
                println!("Role activated: {role}");
                return Ok(());
            }
        }

        return Err(anyhow::anyhow!(
            "Switching USB role failed, URS did not report '{role}' role after 3s"
        ));
    }

    //pub fn set_role(role: &URSRole) -> anyhow::Result<Self> {
    pub fn set_role(sys: &SysRoot, role: &URSRole) -> anyhow::Result<Self> {
        println!("Setting USB role: {role:?}");

        for switch_name in dir_entries(sys.class(USB_ROLE_PATH)) {
            /* Read current role */
            let current_role =
                sysfs_read(sys.class(USB_ROLE_PATH).join(&switch_name).join(ROLE_NODE))?;
            match current_role.as_str() {
                "host" => match role {
                    URSRole::Host => {
                        eprintln!("Already in host mode");
                        return URS::load(sys, &switch_name);
                    }
                    URSRole::Device | URSRole::Unknown => {
                        println!("Switching from host to device role");
                        sysfs_write(
                            sys.class(USB_ROLE_PATH).join(&switch_name).join(ROLE_NODE),
                            "device",
                        )?;
                        Self::wait_for_role(sys, &switch_name, "device")?;

                        return URS::load(sys, &switch_name);
                    }
                },
                "device" => match role {
                    URSRole::Device => {
                        eprintln!("Already in device mode");
                        return URS::load(sys, &switch_name);
                    }
                    URSRole::Host | URSRole::Unknown => {
                        println!("Switching from device to host role");
                        sysfs_write(
                            sys.class(USB_ROLE_PATH).join(&switch_name).join(ROLE_NODE),
                            "host",
                        )?;
                        Self::wait_for_role(sys, &switch_name, "host")?;

                        /*
                         * Only remove gadgets usb-signaller created. A failure
                         * to remove one must not leave the others behind.
                         */
                        println!("Cleaning up gadgets after switch to host role");
                        for gadget_name in discover_gadgets(sys) {
                            if !is_owned_gadget(&gadget_name) {
                                println!(
                                    "ℹ️  Leaving gadget {gadget_name} alone: not created by usb-signaller"
                                );
                                continue;
                            }
                            if let Err(err) = ConfigFsGadget::delete(sys, gadget_name.as_str()) {
                                eprintln!("❌ Failed to remove gadget {gadget_name}: {err:?}");
                            }
                        }

                        return URS::load(sys, &switch_name);
                    }
                },
                _ => {
                    eprintln!("Unknown role: {current_role}");
                }
            }

            return URS::load(sys, &switch_name);
        }

        /* If no usb role switcher has been found for UDC, return false */
        return Err(anyhow::anyhow!("No USB role switcher found!"));
    }

    pub fn load(sys: &SysRoot, switcher_name: &str) -> anyhow::Result<Self> {
        let mut udc: Option<UDC> = None;

        /* Read current role */
        let value = sysfs_read(sys.class(USB_ROLE_PATH).join(switcher_name).join(ROLE_NODE))?;
        let role = match value.as_str() {
            "device" => URSRole::Device,
            "host" => URSRole::Host,
            "none" => URSRole::Unknown,
            _ => unreachable!("USB role mode is invalid: {}", value),
        };

        /* Load UDC in Device role associated with USB Role Switcher, UHCs are not loaded since they are not devices on its own */
        if role == URSRole::Device {
            for entry in dir_entries(
                sys.class(USB_ROLE_PATH)
                    .join(switcher_name)
                    .join(DEVICE_PATH)
                    .join(UDC_PATH),
            ) {
                udc = UDC::load(sys, &entry).ok();
                break;
            }
        }

        return Ok(Self {
            name: switcher_name.to_string(),
            role,
            udc,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysroot::fixture::SysFixture;

    #[test]
    fn host_role_cleanup_only_removes_owned_gadgets() {
        let fixture = SysFixture::new("urs-host");
        fixture.add_role_switch("switch0", "device");
        fixture.add_gadget("smoo", "", true, &["ffs.smoo"], &["ffs.smoo"]);
        /*
         * On a plain directory tree removing these fails (their directories
         * are not empty): the cleanup must carry on and still succeed.
         */
        fixture.add_gadget("usb-signaller-developer", "", true, &["ncm.usb0"], &[]);
        fixture.add_gadget("usb-signaller-mtp", "", true, &["ffs.mtp"], &[]);

        let urs = URS::set_role(&fixture.sys, &URSRole::Host).unwrap();
        assert_eq!(urs.role, URSRole::Host);
        assert!(fixture.exists("sys/kernel/config/usb_gadget/smoo/configs/c.1/ffs.smoo"));
        assert!(fixture.exists("sys/kernel/config/usb_gadget/smoo/functions/ffs.smoo"));
    }
}
