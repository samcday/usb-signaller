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

use crate::gadget::ConfigFsGadget;
use crate::gadget::discover_gadgets;
use crate::service::{service_start, service_stop};
use crate::sysfs::{sysfs_mount_functionfs, sysfs_read, sysfs_umount_functionfs};
use crate::utils::dir_entries;
use std::path::PathBuf;

const DEVICE_TREE_BASE_PATH: &str = "/proc/device-tree";
const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const SYSFS_PROC_BASE_PATH: &str = "/proc/sys";
const NET_PATH: &str = "net";
const IPV4_PATH: &str = "ipv4";
const FORWARD_NODE: &str = "ip_forward";
const UDC_PATH: &str = "udc";
const STATE_NODE: &str = "state";
const COMPATIBLE_NODE: &str = "compatible";

#[derive(Debug)]
pub struct UDC {
    pub name: String,
    pub enabled: bool,
    pub mode: UDCMode,
    pub gadget: Option<ConfigFsGadget>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UDCMode {
    Tethering,
    Developer,
    Charging,
    Netboot,
    MTP,
    Accessory,
    Unknown,
}

pub fn discover_udcs() -> Vec<String> {
    let mut udcs: Vec<String> = vec![];

    for entry in dir_entries(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH)) {
        udcs.push(entry);
    }

    return udcs;
}

impl UDC {
    fn detect_netboot_mode() -> bool {
        /* Netboot hook creates /dev/nbd0 and starts a NBD client */
        return PathBuf::from("/dev/nbd0").exists();
    }

    fn detect_tethering_mode() -> Result<bool, Box<dyn std::error::Error>> {
        /* Tethering mode enables IP forwarding */
        let state = sysfs_read(
            PathBuf::from(SYSFS_PROC_BASE_PATH)
                .join(NET_PATH)
                .join(IPV4_PATH)
                .join(FORWARD_NODE),
        )?;
        if state == "0" {
            return Ok(false);
        } else if state == "1" {
            return Ok(true);
        }

        unreachable!("IP forwarding state is either 0 or 1");
    }

    fn is_enabled(udc_name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        let state = sysfs_read(
            PathBuf::from(SYSFS_CLASS_BASE_PATH)
                .join(UDC_PATH)
                .join(udc_name)
                .join(STATE_NODE),
        )?;
        if state == "attached" || state == "not attached" {
            return Ok(false);
        } else {
            return Ok(true);
        }
    }

    pub fn set_mode(udc: Self, mode: UDCMode) -> Result<Self, Box<dyn std::error::Error>> {
        println!(
            "Setting mode of UDC {} from {:?} to {:?}",
            udc.name, udc.mode, mode
        );

        /* Prevent setting the same mode */
        if udc.mode == mode {
            eprintln!(
                "Already in requested mode: {:?}, ignoring request",
                udc.mode
            );
            let new_udc = UDC::load(&udc.name)?;
            return Ok(new_udc);
        }

        /* Check if we are in readonly mode such as Netboot to prevent changing mode */
        if udc.mode == UDCMode::Netboot {
            eprintln!("Cannot change read-only mode: {:?}", udc.mode);
            let new_udc = UDC::load(&udc.name)?;
            return Ok(new_udc);
        }

        /* Prepare mode switch by creating new gadget with all configuration */
        println!("Preparing gadget mode switch");
        let name;
        let binding = sysfs_read(PathBuf::from(DEVICE_TREE_BASE_PATH).join(COMPATIBLE_NODE))?;
        let serialnumber = binding
            .split("\0")
            .collect::<Vec<&str>>()
            .first()
            .map_or("usb-signaller", |v| v);
        let vendor;
        let product;
        let id_vendor;
        let id_product;
        let default_function;
        let configuration_description;

        match mode {
            UDCMode::Developer => {
                name = "usb-signaller-developer";
                vendor = "Linux Foundation";
                product = "NCM USB gadget (developer)";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0103; /* NCM gadget */
                default_function = "ncm.usb0";
                configuration_description = "Developer mode";
            }
            UDCMode::Tethering => {
                name = "usb-signaller-tethering";
                vendor = "Linux Foundation";
                product = "NCM USB gadget (tethering)";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0103; /* NCM gadget */
                default_function = "ncm.usb0";
                configuration_description = "Tethering mode";
            }
            UDCMode::MTP => {
                name = "usb-signaller-mtp";
                vendor = "Linux Foundation";
                product = "FunctionFS USB gadget (MTP)";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0105; /* FunctionFS gadget */
                default_function = "ffs.mtp";
                configuration_description = "MTP mode";
            }
            UDCMode::Accessory => {
                name = "usb-signaller-accessory";
                vendor = "Google Inc.";
                product = "Android Open Accessory (accessory)";
                id_vendor = 0x18D1; /* Google Inc. */
                id_product = 0x2D00; /* Android Open Accessory (accessory) */
                default_function = "ffs.accessory";
                configuration_description = "Accessory mode";
            }
            UDCMode::Charging => {
                /* Disable current gadget and userspace services to enforce charging-only */
                if let Some(gadget) = udc.gadget {
                    /*
                     * Services: ignore errors since these services might
                     * not be running when starting up. Errors are logged.
                     */
                    match udc.mode {
                        UDCMode::Developer => {
                            let _ = service_stop("usb-moded-developer-mode");
                        }
                        UDCMode::Tethering => {
                            let _ = service_stop("usb-moded-tethering-mode");
                        }
                        UDCMode::MTP => {
                            /* FunctionFS requires to stop the daemon first after which an umount may happen */
                            let _ = service_stop("usb-moded-mtp-mode");
                            let _ = sysfs_umount_functionfs("/dev/mtp");
                        }
                        _ => {
                            println!("No service needs to be ended for mode {mode:?}");
                        }
                    }

                    /* Gadget */
                    let _ = ConfigFsGadget::disable(gadget.name.as_str());
                    ConfigFsGadget::delete(gadget.name.as_str())?;
                }

                return UDC::load(&udc.name);
            }
            UDCMode::Unknown => {
                return Err("Cannot set UDC to mode 'Unknown'".into());
            }
            UDCMode::Netboot => {
                return Err("Cannot set UDC to readonly mode 'Netboot'".into());
            }
        }

        /* Create new gadget with new configuration */
        println!("Creating new gadget with requested configuration");
        let new_gadget = ConfigFsGadget::create(
            name,
            id_vendor,
            id_product,
            vendor,
            product,
            serialnumber,
            default_function,
            configuration_description,
        )?;

        /* If all preparations went well, disable current gadget and enable new one */
        println!("Disabling current active gadget");
        if let Some(ref gadget) = udc.gadget {
            /*
             * Services: ignore errors since these services might
             * not be running when starting up. Errors are logged.
             */
            match udc.mode {
                UDCMode::Developer => {
                    let _ = service_stop("usb-moded-developer-mode");
                }
                UDCMode::Tethering => {
                    let _ = service_stop("usb-moded-tethering-mode");
                }
                UDCMode::MTP => {
                    /* FunctionFS requires to stop the daemon first after which an umount may happen */
                    let _ = service_stop("usb-moded-mtp-mode");
                    let _ = sysfs_umount_functionfs("/dev/mtp");
                }
                _ => {
                    println!("No service needs to be ended for mode {mode:?}");
                }
            }

            /* Disable gadget, if necessary */
            let _ = ConfigFsGadget::disable(gadget.name.as_str());
        }

        /* If we get to this point, the new gadget is activated, remove the old gadget */
        if let Some(gadget) = udc.gadget {
            println!("Removing old gadget: {}", gadget.name);
            ConfigFsGadget::delete(gadget.name.as_str())?;
        }

        /* Launch userspace services needed for gadget */
        println!("Launching userspace services and enable new gadget");
        match mode {
            UDCMode::Developer => {
                /* Enable gadget first */
                let _ = match ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!("Failed to enable gadget: {} ({:?})", new_gadget.name, error);
                        let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                        ConfigFsGadget::delete(new_gadget.name.as_str())?;
                        let new_udc = UDC::load(&udc.name)?;

                        return Ok(new_udc);
                    }
                };

                /* Start userspace service */
                if let Ok(()) = service_start("usb-moded-developer-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }
            }
            UDCMode::Tethering => {
                /* Enable gadget first */
                let _ = match ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!("Failed to enable gadget: {} ({:?})", new_gadget.name, error);
                        let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                        ConfigFsGadget::delete(new_gadget.name.as_str())?;
                        let new_udc = UDC::load(&udc.name)?;

                        return Ok(new_udc);
                    }
                };

                /* Start userspace service */
                if let Ok(()) = service_start("usb-moded-tethering-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }
            }
            UDCMode::MTP => {
                /* FunctionFS requires to mount first before the daemon starts */
                if let Ok(()) = sysfs_mount_functionfs("mtp", "/dev/mtp") {
                    println!("Gadget FunctionFS mounted: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to mount gadget FunctionFS: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                /* Start userspace service */
                if let Ok(()) = service_start("usb-moded-mtp-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                /* Enable gadget now */
                let _ = match ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!("Failed to enable gadget: {} ({:?})", new_gadget.name, error);
                        /* Stop userspace service */
                        let _ = service_stop("usb-moded-mtp-mode");

                        /* Unmount FunctionFS again */
                        let _ = sysfs_umount_functionfs("/dev/mtp");

                        /* Remove new gadget */
                        let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                        ConfigFsGadget::delete(new_gadget.name.as_str())?;
                        let new_udc = UDC::load(&udc.name)?;

                        return Ok(new_udc);
                    }
                };
            }
            _ => {
                println!("No service needs to be started for mode {mode:?}");
            }
        }

        /* Update UDC structure */
        let new_udc = UDC::load(&udc.name)?;

        return Ok(new_udc);
    }

    pub fn load(udc_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut mode = UDCMode::Charging;
        let mut gadget = None;

        /* UDC is enabled when not 'attached' or 'not attached', for example: 'configured' */
        let enabled = Self::is_enabled(udc_name)?;

        /* Try to find a gadget assigned to the UDC, if enabled */
        if enabled {
            for entry in discover_gadgets() {
                let entry = ConfigFsGadget::load(&entry)?;
                if udc_name == entry.udc {
                    if entry.enabled {
                        /* USB Ethernet NCM gadget */
                        if entry.configs[0].functions[0].name.starts_with("ncm.") {
                            /* Tethering mode allows IP forwarding such as using mobile data */
                            if Self::detect_tethering_mode()? {
                                mode = UDCMode::Tethering;
                            /* Netboot enforces the USB port into an readonly state */
                            } else if Self::detect_netboot_mode() {
                                mode = UDCMode::Netboot;
                            /* Developer mode only allows local data transfer */
                            } else {
                                mode = UDCMode::Developer;
                            }
                        /* USB FunctionFS MTP gadget */
                        } else if entry.configs[0].functions[0].name.starts_with("ffs.mtp") {
                            mode = UDCMode::MTP;
                        /* USB FunctionFS Accessory gadget */
                        } else if entry.configs[0].functions[0]
                            .name
                            .starts_with("ffs.accessory")
                        {
                            mode = UDCMode::Accessory;
                        } else {
                            mode = UDCMode::Unknown;
                            eprintln!(
                                "Cannot determine mode for gadget function {}",
                                entry.configs[0].functions[0].name
                            );
                        }
                    }
                    gadget = Some(entry);
                    break;
                }
            }
        }

        return Ok(Self {
            name: udc_name.to_string(),
            enabled,
            mode,
            gadget,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires hardware with an UDC, use ./scripts/run-tests"]
    fn load_udc() {
        let names = discover_udcs();
        let udc = UDC::load(names.first().unwrap());
        assert!(udc.is_ok());
    }
}
