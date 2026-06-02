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

use std::fs::DirEntry;
use std::path::PathBuf;
use std::fs::read_dir;
use std::thread;
use std::time::Duration;
use crate::udc::UDC;
use crate::sysfs::{sysfs_read, sysfs_write};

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

#[derive(Debug, Clone, PartialEq)]
pub enum URSRole {
    Host,
    Device,
    Unknown
}

pub fn discover_urss() -> Vec<String> {
    let mut urss: Vec<String> = vec!();

    if let Ok(entries) = read_dir(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH)) {
        for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
            if let Some(dir_entry) = entry.path().file_name() {
                if let Some(name) = dir_entry.to_str() {
                    urss.push(String::from(name));
                }
            }
        }
    }

    return urss;
}

impl URS {
    pub fn set_role(role: &URSRole) -> Result<Self, Box<dyn std::error::Error>> {
        println!("USB role: {:?}", role);
        if let Ok(entries) = read_dir(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(switch_name) = dir_entry.to_str() {
                        /* Read current role */
                        let current_role = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE))?;
                        match current_role.as_str() {
                            "host" => {
                                match role {
                                    URSRole::Host => { eprintln!("Already in host mode"); return Ok(URS::load(switch_name)?); }
                                    URSRole::Device | URSRole::Unknown => {
                                        println!("Switching from host to device role");
                                        sysfs_write(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE), "device")?;

                                        /* Wait  */
                                        let mut count = 0;
                                        loop {
                                            let value = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE))?;
                                            if value == "device" {
                                                break;
                                            }

                                            if count >= 10 {
                                                return Err("Timeout waiting for device mode!".into());
                                            }
                                            count += 1;
                                            thread::sleep(Duration::from_millis(1000));
                                        }
                                        /* Wait until UDC appears */
                                        /*println!("Waiting for UDC to appear");
                                        let mut count = 0;
                                        while !PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(DEVICE_PATH).join(UDC_PATH).exists() {
                                            if count >= 10 {
                                                return Err("Timeout waiting for host mode!".into());
                                            }
                                            count += 1;
                                            thread::sleep(Duration::from_millis(1000));
                                        }*/
                                        println!("Device role active");

                                        return Ok(URS::load(switch_name)?);
                                    }
                                }
                            },
                            "device" => {
                                match role {
                                    URSRole::Device => { eprintln!("Already in device mode"); return Ok(URS::load(switch_name)?); }
                                    URSRole::Host | URSRole::Unknown => {
                                        println!("Switching from device to host role");
                                        sysfs_write(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE), "host")?;


                                        /* Wait  */
                                        println!("Waiting for UDC to disappear");
                                        let mut count = 0;
                                        loop {
                                            let value = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(ROLE_NODE))?;
                                            if value == "host" {
                                                break;
                                            }

                                            if count >= 10 {
                                                return Err("Timeout waiting for host mode!".into());
                                            }
                                            count += 1;
                                            thread::sleep(Duration::from_millis(1000));
                                        }
                                        /* Wait until UDC disappears */
                                        /*println!("Waiting for UDC to disappear");
                                        let mut count = 0;
                                        while PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switch_name).join(DEVICE_PATH).join(UDC_PATH).exists() {
                                            if count >= 10 {
                                                return Err("Timeout waiting for host mode!".into());
                                            }
                                            count += 1;
                                            thread::sleep(Duration::from_millis(1000));
                                        }*/
                                        println!("Host role active");

                                        return Ok(URS::load(switch_name)?);
                                    }
                                }
                            },
                            _ => {
                                eprintln!("Unknown role: {}", current_role)
                            }
                        }

                        return Ok(URS::load(switch_name)?);
                    }
                }
            }
        }

        /* If no usb role switcher has been found for UDC, return false */
        return Err("No USB role switcher found!".into());
    }

    pub fn load(switcher_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut udc: Option<UDC> = None;
        let role: URSRole;

        /* Read current role */
        let value = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switcher_name).join(ROLE_NODE))?;
        match value.as_str() {
            "device" => { role = URSRole::Device },
            "host" => { role = URSRole::Host },
            "none" => { role = URSRole::Unknown },
            _ => unreachable!("USB role mode is invalid: {}", value)
        }

        /* Load UDC in Device role associated with USB Role Switcher, UHCs are not loaded since they are not devices on its own */
        if role == URSRole::Device {
            if let Ok(entries) = read_dir(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(USB_ROLE_PATH).join(switcher_name).join(DEVICE_PATH).join(UDC_PATH)) {
                for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                    if let Some(dir_entry) = entry.path().file_name() {
                        if let Some(name) = dir_entry.to_str() {
                            udc = UDC::load(name).ok();
                            break;
                        }
                    }
                }
            }
        }

        return Ok(Self {
            name: switcher_name.to_string(),
            role: role,
            udc: udc
        });
    }
}
