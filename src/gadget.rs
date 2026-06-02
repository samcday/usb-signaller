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
use crate::sysfs::{sysfs_read, sysfs_write, sysfs_mkdir, sysfs_symlink, sysfs_rm};
use std::path::PathBuf;
use std::fs::read_dir;
use std::fs::DirEntry;
use std::thread;
use std::time::Duration;

const CONFIGFS_BASE_PATH: &str = "/sys/kernel/config";
const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const USB_GADGET_PATH: &str = "usb_gadget";
const LANGUAGE_PATH: &str = "0x409";
const STRINGS_PATH: &str = "strings";
const CONFIGS_PATH: &str = "configs";
const FUNCTIONS_PATH: &str = "functions";
const DEFAULT_CONFIG_PATH: &str = "c.1";
const UDC_NODE: &str = "UDC";
const ID_VENDOR_NODE: &str = "idVendor";
const ID_PRODUCT_NODE: &str = "idProduct";
const MANUFACTURER_NODE: &str = "manufacturer";
const PRODUCT_NODE: &str = "product";
const SERIALNUMBER_NODE: &str = "serialnumber";
const CONFIGURATION_NODE: &str = "configuration";
const UDC_PATH: &str = "udc";
const STATE_NODE: &str = "state";

#[derive(Debug)]
pub struct ConfigFsGadget {
    pub name: String,
    pub udc: String,
    pub id_vendor: u16,
    pub id_product: u16,
    pub manufacturer: String,
    pub product: String,
    pub serialnumber: String,
    pub enabled: bool,
    pub configs: Vec<ConfigFsGadgetConfiguration>,
    pub functions: Vec<ConfigFsGadgetFunction>
}

#[derive(Debug)]
pub struct ConfigFsGadgetConfiguration {
    pub name: String,
    pub configuration: String,
    pub functions: Vec<ConfigFsGadgetFunction>
}

#[derive(Debug)]
pub struct ConfigFsGadgetFunction {
    pub name: String
}

pub fn discover_gadgets() -> Vec<ConfigFsGadget> {
    let mut gadgets: Vec<ConfigFsGadget> = vec!();

    if let Ok(entries) = read_dir(PathBuf::from(CONFIGFS_BASE_PATH).join(USB_GADGET_PATH)) {
        for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
            if let Some(dir_entry) = entry.path().file_name() {
                if let Some(name) = dir_entry.to_str() {
                    if let Ok(gadget) = ConfigFsGadget::load(name) {
                        gadgets.push(gadget);
                    }
                }
            }
        }
    }
    
    return gadgets;
}

impl ConfigFsGadget {
    fn configfs_base_path(name: &str) -> PathBuf {
        let base_path = PathBuf::from(CONFIGFS_BASE_PATH).join(USB_GADGET_PATH).join(name);

        return base_path;
    }

    fn discover_functions(gadget_name: &str) -> Vec<ConfigFsGadgetFunction> {
        let mut functions: Vec<ConfigFsGadgetFunction> = vec!();

        if let Ok(entries) = read_dir(PathBuf::from(CONFIGFS_BASE_PATH).join(USB_GADGET_PATH).join(gadget_name).join(FUNCTIONS_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(function_name) = dir_entry.to_str() {
                        functions.push(ConfigFsGadgetFunction {
                            name: function_name.to_string()
                        })
                    }
                }
            }
        }

        return functions;
    }

    fn discover_configurations(gadget_name: &str) -> Vec<ConfigFsGadgetConfiguration> {
        let mut configurations: Vec<ConfigFsGadgetConfiguration> = vec!();

        if let Ok(entries) = read_dir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(config_name) = dir_entry.to_str() {
                        let functions: Vec<ConfigFsGadgetFunction> = Self::discover_functions(gadget_name).into_iter().filter_map(|f| Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name).join(&f.name).exists().then_some(f)).collect::<Vec<ConfigFsGadgetFunction>>();
                        let Ok(configuration) = sysfs_read(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(CONFIGURATION_NODE)) else { continue };

                        configurations.push(ConfigFsGadgetConfiguration {
                            name: config_name.to_string(),
                            configuration: configuration,
                            functions: functions
                        })
                    }
                }
            }
        }

        return configurations;
    }

    pub fn enable(gadget_name: &str, udc_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        sysfs_write(Self::configfs_base_path(gadget_name).join(UDC_NODE), udc_name)?;

        /* Block until UDC enters 'configured' mode before gadget is considered enabled */
        for _n in 1..10 {
            let state = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH).join(udc_name).join(STATE_NODE))?;
            if state == "configured" {
                return Ok(())
            }
            thread::sleep(Duration::from_millis(1000));
        }

        return Err("Enabling gadget failed, UDC did not enter 'configured' mode after 10s".into());

    }

    pub fn disable(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let udc_name = sysfs_read(Self::configfs_base_path(gadget_name).join(UDC_NODE))?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(UDC_NODE), "\n")?;

        /* Block until UDC enters 'not attached' mode before gadget is considered disabled */
        for _n in 1..10 {
            let state = sysfs_read(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH).join(&udc_name).join(STATE_NODE))?;
            if state == "not attached" {
                return Ok(())
            }
            thread::sleep(Duration::from_millis(1000));
        }

        return Err("Disabling gadget failed, UDC did not enter 'not attached' mode after 10s".into());
    }

    pub fn create(gadget_name: &str, id_vendor: u16, id_product: u16, manufacturer: &str, product: &str, serialnumber: &str, default_function: &str, configuration_description: &str) -> Result<Self, Box<dyn std::error::Error>> {
        if Self::configfs_base_path(gadget_name).exists() {
            //return Err(format!("Gadget already exists: {}", Self::configfs_base_path(gadget_name).display()).into());
            ConfigFsGadget::delete(gadget_name)?;
        }

        /* Create gadget */
        sysfs_mkdir(Self::configfs_base_path(gadget_name))?;
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH))?;

        /* Create default function */
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(default_function))?;

        /* Create configuration */
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH))?;
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(STRINGS_PATH).join(LANGUAGE_PATH))?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(STRINGS_PATH).join(LANGUAGE_PATH).join(CONFIGURATION_NODE), configuration_description)?;

        /* Link single function to configuration to expose this function when the gadget is enabled */
        sysfs_symlink(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(default_function), Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(default_function))?;

        /* Write properties */
        sysfs_write(Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE), format!("{:#04x}", id_vendor).as_str())?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE), format!("{:#04x}", id_product).as_str())?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(MANUFACTURER_NODE), manufacturer)?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(PRODUCT_NODE), product)?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(SERIALNUMBER_NODE), serialnumber)?;

        return Self::load(gadget_name);
    }

    pub fn load(gadget_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        if !Self::configfs_base_path(gadget_name).exists() {
            return Err(format!("Gadget does not exists: {}", Self::configfs_base_path(gadget_name).display()).into());
        }

        /* Load gadget */
        let udc = sysfs_read(Self::configfs_base_path(gadget_name).join(UDC_NODE))?;
        let enabled = !udc.is_empty();
        let id_vendor = sysfs_read(Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE))?;
        let id_product = sysfs_read(Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE))?;

        return Ok(Self {
            name: gadget_name.to_string(),
            udc: udc,
            id_vendor: u16::from_str_radix(id_vendor.trim_start_matches("0x"), 16)?,
            id_product: u16::from_str_radix(id_product.trim_start_matches("0x"), 16)?,
            manufacturer: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(MANUFACTURER_NODE))?,
            product: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(PRODUCT_NODE))?,
            serialnumber: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(SERIALNUMBER_NODE))?,
            enabled: enabled,
            configs: Self::discover_configurations(gadget_name),
            functions: Self::discover_functions(gadget_name)
        })
    }

    pub fn delete(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        /* Remove configuration, linked functions, and configuration strings */
        if let Ok(entries) = read_dir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(config_name) = dir_entry.to_str() {
                        /* Configuration strings */
                        sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name).join(STRINGS_PATH).join(LANGUAGE_PATH))?;

                        /* Functions are symlinked into a configuration, remove them */
                        if let Ok(subentries) = read_dir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name)) {
                            for subentry in subentries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                                if subentry.path().is_symlink() {
                                    sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name).join(subentry.path()))?;
                                }
                            }
                        }

                        /* Configuration */
                        sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(config_name))?;
                    }
                }
            }
        }

        /* Remove functions */
        if let Ok(entries) = read_dir(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(function_name) = dir_entry.to_str() {
                        sysfs_rm(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(function_name))?;
                    }
                }
            }
        }

        /* Remove gadget strings */
        if let Ok(entries) = read_dir(Self::configfs_base_path(gadget_name).join(STRINGS_PATH)) {
            for entry in entries.into_iter().filter_map(|e| e.ok()).collect::<Vec<DirEntry>>() {
                if let Some(dir_entry) = entry.path().file_name() {
                    if let Some(language) = dir_entry.to_str() {
                        sysfs_rm(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(language))?;
                    }
                }
            }
        }

        /* Remove gadget */
        sysfs_rm(Self::configfs_base_path(gadget_name))?;

        return Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_not_existing_gadget() {
        let result = ConfigFsGadget::load("non-existing-gadget");
        assert!(result.unwrap_err().to_string().contains("Gadget does not exists:"));
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module"]
    fn properties() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("properties");

        /* Create gadget */
        let result = ConfigFsGadget::create("properties", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description");

        /* Properties */
        if let Ok(g) = result {
            assert_eq!(g.name, "properties");
            assert_eq!(g.id_vendor, 0x123);
            assert_eq!(g.id_product, 0x456);
            assert_eq!(g.manufacturer, "manufacturer");
            assert_eq!(g.product, "product");
            assert_eq!(g.serialnumber, "serialnumber");
            assert_eq!(g.functions[0].name, "ncm.usb0");
            assert_eq!(g.functions.len(), 1);
            assert_eq!(g.configs[0].configuration, "configuration-description");
            assert_eq!(g.configs.len(), 1);
        } else {
            unreachable!();
        }

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("properties").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module"]
    fn create_existing_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create("existing-gadget", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description");

        /* Try to create the same gadget again */
        let error = ConfigFsGadget::create("existing-gadget", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description");   
        assert!(error.unwrap_err().to_string().contains("Gadget already exists:"));

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("existing-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module"]
    fn create_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("new-gadget");

        /* Create gadget */
        assert!(ConfigFsGadget::create("new-gadget", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description").is_ok());

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("new-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module"]
    fn load_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("load-gadget");

        /* Create gadget */
        let _ = ConfigFsGadget::create("load-gadget", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description");

        /* Load gadget */
        let result = ConfigFsGadget::load("load-gadget");
        assert!(result.is_ok());
        assert_eq!(result.unwrap().name, "load-gadget");

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("load-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module"]
    fn delete_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create("delete-gadget", 0x123, 0x456, "manufacturer", "product", "serialnumber", "ncm.usb0", "configuration-description");

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("delete-gadget").is_ok());
    }
}
