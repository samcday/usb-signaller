use std::path::PathBuf;
use std::fs::{DirEntry,read_dir};
use std::process::Command;
use crate::sysfs::{sysfs_mkdir, sysfs_rm, sysfs_read};
use crate::gadget::ConfigFsGadget;
use crate::gadget::discover_gadgets;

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
    pub gadget: Option<ConfigFsGadget>
}

#[derive(Debug, Clone, PartialEq)]
pub enum UDCMode {
    Tethering,
    Developer,
    Charging,
    Netboot,
    MTP,
    Accessory,
    Unknown
}

pub fn discover_udcs() -> Vec<String> {
    let mut udcs: Vec<String> = vec!();

    if let Ok(entries) = read_dir(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH)) {
        for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
            if let Some(dir_entry) = entry.path().file_name() {
                if let Some(name) = dir_entry.to_str() {
                    udcs.push(String::from(name));
                }
            }
        }
    }

    return udcs;
}

pub fn start_service(service: &str) -> Result<(), Box<dyn std::error::Error>> {
    let result;

    /* Systemd */
    if PathBuf::from("/run/systemd").exists() {
        result = Command::new("systemctl").args(["start", service]).output();
        if result.is_err() || !result?.status.success() {
            return Err(format!("Failed to start systemd service: {}", service).into());
        }
    /* OpenRC */
    } else if PathBuf::from("/etc/rc.conf").exists() {
        result = Command::new("rc-service").args([service, "start"]).output();
        if result.is_err() || !result?.status.success() {
            return Err(format!("Failed to start OpenRC service: {}", service).into());
        }
    } else {
        return Err("Unsupported init system, cannot start service".into());
    }

    return Ok(())
}

pub fn stop_service(service: &str) -> Result<(), Box<dyn std::error::Error>> {
    let result;

    /* Systemd */
    if PathBuf::from("/run/systemd").exists() {
        result = Command::new("systemctl").args(["stop", service]).output();
        if result.is_err() || !result?.status.success() {
            return Err(format!("Failed to stop systemd service: {}", service).into());
        }
    /* OpenRC */
    } else if PathBuf::from("/etc/rc.conf").exists() {
        result = Command::new("rc-service").args([service, "stop"]).output();
        if result.is_err() || !result?.status.success() {
            return Err(format!("Failed to stop OpenRC service: {}", service).into());
        }
    } else {
        return Err("Unsupported init system, cannot stop service".into());
    }

    return Ok(())
}

pub fn mount_functionfs(function: &str, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let result_mount;

    /* Cannot mount if FunctionFS was already mounted before */
    if PathBuf::from(path).join("ep0").exists() {
        eprintln!("FunctionFS already mounted at: {}, cannot mount", path);

        /* Maybe the mount dir still exists, try to remove it */
        if PathBuf::from(path).exists() {
            eprintln!("Cleaning up mount directory...");
            let _ = sysfs_rm(PathBuf::from(path));
        }

        return Ok(());
    }

    /* Create directory for mounting, ignore error as it might already exist */
    let _ = sysfs_mkdir(PathBuf::from(path));

    /* Perform actual mount */
    result_mount = Command::new("mount").args(["-o", "mode=0770,uid=0,gid=10000", "-t", "functionfs", function, path]).output();
    if result_mount.is_err() || !result_mount?.status.success() {
        return Err(format!("Unable to mount FunctionFS at: {}", path).into());
    }

    return Ok(());
}

pub fn umount_functionfs(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let result_umount;
    let result_rm;

    /* Cannot unmount if FunctionFS was not mounted before */
    if !PathBuf::from(path).join("ep0").exists() {
        eprintln!("FunctionFS not mounted at: {}, cannot unmount", path);

        /* Maybe the mount dir still exists, try to remove it */
        if PathBuf::from(path).exists() {
            eprintln!("Cleaning up mount directory...");
            let _ = sysfs_rm(PathBuf::from(path));
        }

        return Ok(());
    }

    /* Umount */
    result_umount = Command::new("umount").args([path]).output();
    if result_umount.is_err() || !result_umount?.status.success() {
        return Err(format!("Unable to umount FunctionFS at: {}", path).into());
    }

    /* Remove mount directory */
    result_rm = sysfs_rm(PathBuf::from(path));
    if result_rm.is_err() {
        return Err(format!("Unable to remove FunctionFS mount directory: {}", path).into());
    }

    return Ok(());
}

impl UDC {
    fn detect_netboot_mode() -> bool {
        /* Netboot hook creates /dev/nbd0 and starts a NBD client */
        return PathBuf::from("/dev/nbd0").exists();
    }

    fn detect_tethering_mode() -> Result<bool, Box<dyn std::error::Error>> {
        /* Tethering mode enables IP forwarding */
        let state = sysfs_read(PathBuf::from(SYSFS_PROC_BASE_PATH).join(NET_PATH).join(IPV4_PATH).join(FORWARD_NODE))?;
        if state == "0" {
            return Ok(false);
        } else if state == "1" {
            return Ok(true);
        }

        unreachable!("IP forwarding state is either 0 or 1");
    }

    fn is_enabled(udc_name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        let state = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH).join(udc_name).join(STATE_NODE))?;
        if state == "attached" || state == "not attached" {
            return Ok(false);
        } else {
            return Ok(true);
        }
    }

    pub fn set_mode(udc: Self, mode: UDCMode) -> Result<Self, Box<dyn std::error::Error>> {
        println!("Setting mode of UDC {} from {:?} to {:?}", udc.name, udc.mode, mode);

        /* Prevent setting the same mode */
        if udc.mode == mode {
            eprintln!("Already in requested mode: {:?}, ignoring request", udc.mode);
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
        println!("Preparing mode switch");
        let name;
        let binding = sysfs_read(PathBuf::from(DEVICE_TREE_BASE_PATH).join(COMPATIBLE_NODE))?;
        let serialnumber = binding.split("\0").collect::<Vec<&str>>().first().map_or("usb-signaller", |v| v);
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
            },
            UDCMode::Tethering => {
                name = "usb-signaller-tethering";
                vendor = "Linux Foundation";
                product = "NCM USB gadget (tethering)";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0103; /* NCM gadget */
                default_function = "ncm.usb0";
                configuration_description = "Tethering mode";
            },
            UDCMode::MTP => {
                name = "usb-signaller-mtp";
                vendor = "Linux Foundation";
                product = "FunctionFS USB gadget (MTP)";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0105; /* FunctionFS gadget */
                default_function = "ffs.mtp";
                configuration_description = "MTP mode";
            },
            UDCMode::Accessory => {
                name = "usb-signaller-accessory";
                vendor = "Google Inc.";
                product = "Android Open Accessory (accessory)";
                id_vendor = 0x18D1; /* Google Inc. */
                id_product = 0x2D00; /* Android Open Accessory (accessory) */
                default_function = "ffs.accessory";
                configuration_description = "Accessory mode";
            },
            UDCMode::Charging => {
                /* Disable current gadget and userspace services to enforce charging-only */
                if let Some(gadget) = udc.gadget {
                    /* 
                     * Services: ignore errors since these services might 
                     * not be running when starting up. Errors are logged.
                     */
                    match udc.mode {
                        UDCMode::Developer => {
                            let _ = stop_service("usb-moded-developer-mode");
                        },
                        UDCMode::Tethering => {
                            let _ = stop_service("usb-moded-tethering-mode");
                        },
                        UDCMode::MTP => {
                            /* FunctionFS requires to stop the daemon first after which an umount may happen */
                            let _ = stop_service("usb-moded-mtp-mode");
                            let _ = umount_functionfs("/dev/mtp");
                        }
                        _ => {
                            println!("No service needs to be ended for mode {:?}", mode);
                        }
                    }

                    /* Gadget */
                    let _ = ConfigFsGadget::disable(gadget.name.as_str());
                    ConfigFsGadget::delete(gadget.name.as_str())?;
                }
                return Ok(UDC::load(&udc.name)?);
            },
            UDCMode::Unknown => {
                return Err("Cannot set UDC to mode 'Unknown'".into());
            },
            UDCMode::Netboot => {
                return Err("Cannot set UDC to readonly mode 'Netboot'".into());
            }
        }

        /* Create new gadget with new configuration */
        println!("Creating new gadget with requested configuration");
        let new_gadget = ConfigFsGadget::create(name, id_vendor, id_product, vendor, product, serialnumber, default_function, configuration_description)?;

        /* If all preparations went well, disable current gadget and enable new one */
        println!("Disabling current active gadget");
        if let Some(ref gadget) = udc.gadget {
            /* 
             * Services: ignore errors since these services might 
             * not be running when starting up. Errors are logged.
             */
            match udc.mode {
                UDCMode::Developer => {
                    let _ = stop_service("usb-moded-developer-mode");
                },
                UDCMode::Tethering => {
                    let _ = stop_service("usb-moded-tethering-mode");
                },
                UDCMode::MTP => {
                    /* FunctionFS requires to stop the daemon first after which an umount may happen */
                    let _ = stop_service("usb-moded-mtp-mode");
                    let _ = umount_functionfs("/dev/mtp");
                }
                _ => {
                    println!("No service needs to be ended for mode {:?}", mode);
                }
            }

            /* Disable gadget, if necessary */
            let _ = ConfigFsGadget::disable(gadget.name.as_str());
        }

        /* Launch userspace services needed for gadget */
        println!("Launching userspace services and enable new gadget");
        match mode {
            UDCMode::Developer => {
                if let Ok(_) = ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    println!("Gadget enabled: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to enable gadget: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                if let Ok(_) = start_service("usb-moded-developer-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }
            },
            UDCMode::Tethering => {
                if let Ok(_) = ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    println!("Gadget enabled: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to enable gadget: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                if let Ok(_) = start_service("usb-moded-tethering-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }
            },
            UDCMode::MTP => {
                /* FunctionFS requires to mount first before the daemon starts */
                if let Ok(_) = mount_functionfs("mtp", "/dev/mtp") {
                    println!("Gadget FunctionFS mounted: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to mount gadget FunctionFS: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                if let Ok(_) = start_service("usb-moded-mtp-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }

                /* Enable gadget now */
                if let Ok(_) = ConfigFsGadget::enable(new_gadget.name.as_str(), &udc.name) {
                    println!("Gadget enabled: {}", new_gadget.name);
                } else {
                    eprintln!("Failed to enable gadget: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(new_gadget.name.as_str());
                    ConfigFsGadget::delete(new_gadget.name.as_str())?;
                    let new_udc = UDC::load(&udc.name)?;

                    return Ok(new_udc);
                }
            }
            _ => {
                println!("No service needs to be started for mode {:?}", mode);
            }
        }

        /* If we get to this point, the new gadget is activated, remove the old gadget */
        if let Some(gadget) = udc.gadget {
            println!("Removing old gadget: {}", gadget.name);
            ConfigFsGadget::delete(gadget.name.as_str())?;
        }

        /* Update UDC structure */
        let new_udc = UDC::load(&udc.name)?;

        return Ok(new_udc);
    }

    pub fn load(udc_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut mode = UDCMode::Charging;
        let enabled;
        let mut gadget = None;

        println!("Loading UDC: {}", udc_name);

        /* UDC is enabled when not 'attached' or 'not attached', for example: 'configured' */
        enabled = Self::is_enabled(udc_name)?;

        /* Try to find a gadget assigned to the UDC, if enabled */
        if enabled {
            for entry in discover_gadgets() {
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
                        } else if entry.configs[0].functions[0].name.starts_with("ffs.accessory") {
                            mode = UDCMode::Accessory;
                        } else {
                            mode = UDCMode::Unknown;
                            eprintln!("Cannot determine mode for gadget function {}", entry.configs[0].functions[0].name);
                        }
                    }
                    gadget = Some(entry);
                    break;
                }
            }
        }

        return Ok(Self {
            name: udc_name.to_string(),
            enabled: enabled,
            mode: mode,
            gadget: gadget
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires hardware with an UDC"]
    fn load_udc() {
        let names = discover_udcs();
        let udc = UDC::load(names.first().unwrap());
        assert!(udc.is_ok());

        /* This test will only succeed if the hardware has an UDC! */
        if let Ok(u) = udc {
            assert!(u.gadget.is_some());
        }
        else {
            unreachable!();
        }
    }
}
