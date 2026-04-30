use std::path::PathBuf;
use std::fs::{DirEntry,read_dir};
use crate::sysfs::sysfs_read;
use crate::gadget::ConfigFsGadget;
use crate::gadget::discover_gadgets;

const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const SYSFS_PROC_BASE_PATH: &str = "/proc/sys";
const NET_PATH: &str = "net";
const IPV4_PATH: &str = "ipv4";
const FORWARD_NODE: &str = "ip_forward";
const UDC_PATH: &str = "udc";
const STATE_NODE: &str = "state";

#[derive(Debug)]
pub struct UDC {
    pub name: String,
    pub enabled: bool,
    pub mode: UDCMode,
    pub gadget: Option<ConfigFsGadget>
}

#[derive(Debug)]
pub enum UDCMode {
    Disconnected,
    Tethering,
    Developer,
    Charging,
    Netboot,
    MTP,
    Accessory,
    MassStorage,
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

    fn is_connected(udc_name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        /* If the USB cable is unplugged, the UDC reports 'not attached' */
        let state = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH).join(udc_name).join(STATE_NODE))?;
        if state == "not attached" {
            return Ok(false);
        } else {
            return Ok(true);
        }
    }

    fn is_enabled(udc_name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        let state = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH).join(udc_name).join(STATE_NODE))?;
        if state == "attached" || state == "not attached" {
            return Ok(false);
        } else {
            return Ok(true);
        }
    }

    pub fn load(udc_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut mode;
        let enabled;
        let mut gadget = None;

        /* If connected, we are at least charging. */
        if Self::is_connected(udc_name)? {
            mode = UDCMode::Charging;
        } else {
            mode = UDCMode::Disconnected;
        }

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
                        /* USB Mass Storage gadget */
                        } else if entry.configs[0].functions[0].name.starts_with("mass_storage.") {
                            mode = UDCMode::MassStorage;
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
