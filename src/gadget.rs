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
use crate::sysfs::{sysfs_mkdir, sysfs_read, sysfs_rm, sysfs_symlink, sysfs_write};
use crate::utils::dir_entries;
use std::fs::DirEntry;
use std::fs::read_dir;
use std::path::PathBuf;

const CONFIGFS_BASE_PATH: &str = "/sys/kernel/config";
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
const DEV_ADDR_NODE: &str = "dev_addr";
const HOST_ADDR_NODE: &str = "host_addr";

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
    pub functions: Vec<ConfigFsGadgetFunction>,
}

#[derive(Debug)]
pub struct ConfigFsGadgetConfiguration {
    pub name: String,
    pub configuration: String,
    pub functions: Vec<ConfigFsGadgetFunction>,
}

#[derive(Debug)]
pub struct ConfigFsGadgetFunction {
    pub name: String,
}

pub fn discover_gadgets() -> Vec<String> {
    let mut gadgets: Vec<String> = vec![];

    for entry in dir_entries(PathBuf::from(CONFIGFS_BASE_PATH).join(USB_GADGET_PATH)) {
        gadgets.push(entry);
    }

    return gadgets;
}

impl ConfigFsGadget {
    fn stable_ethernet_addresses(identity: &str) -> (String, String) {
        let mut hash = 0xcbf29ce484222325_u64;
        for byte in identity.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let bytes = hash.to_be_bytes();
        let suffix = format!(
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4]
        );

        /* 02 and 06 are distinct, locally administered, unicast addresses. */
        (format!("02:{suffix}"), format!("06:{suffix}"))
    }

    fn configfs_base_path(name: &str) -> PathBuf {
        return PathBuf::from(CONFIGFS_BASE_PATH)
            .join(USB_GADGET_PATH)
            .join(name);
    }

    pub(crate) fn udc_binding(gadget_name: &str) -> Result<String, Box<dyn std::error::Error>> {
        return sysfs_read(Self::configfs_base_path(gadget_name).join(UDC_NODE));
    }

    fn discover_functions(gadget_name: &str) -> Vec<ConfigFsGadgetFunction> {
        let mut functions: Vec<ConfigFsGadgetFunction> = vec![];

        for entry in dir_entries(
            PathBuf::from(CONFIGFS_BASE_PATH)
                .join(USB_GADGET_PATH)
                .join(gadget_name)
                .join(FUNCTIONS_PATH),
        ) {
            functions.push(ConfigFsGadgetFunction {
                name: entry.to_string(),
            })
        }

        return functions;
    }

    fn discover_configurations(gadget_name: &str) -> Vec<ConfigFsGadgetConfiguration> {
        let mut configurations: Vec<ConfigFsGadgetConfiguration> = vec![];

        for entry in dir_entries(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH)) {
            let functions: Vec<ConfigFsGadgetFunction> = Self::discover_functions(gadget_name)
                .into_iter()
                .filter_map(|f| {
                    Self::configfs_base_path(gadget_name)
                        .join(CONFIGS_PATH)
                        .join(&entry)
                        .join(&f.name)
                        .exists()
                        .then_some(f)
                })
                .collect::<Vec<ConfigFsGadgetFunction>>();
            let Ok(configuration) = sysfs_read(
                Self::configfs_base_path(gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(CONFIGURATION_NODE),
            ) else {
                continue;
            };

            configurations.push(ConfigFsGadgetConfiguration {
                name: entry.to_string(),
                configuration,
                functions,
            })
        }

        return configurations;
    }

    pub fn enable(gadget_name: &str, udc_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let udc_path = Self::configfs_base_path(gadget_name).join(UDC_NODE);
        let current_udc = Self::udc_binding(gadget_name)?;

        if current_udc == udc_name {
            return Ok(());
        }

        if !current_udc.is_empty() {
            return Err(
                format!("Gadget '{gadget_name}' is already bound to UDC '{current_udc}'").into(),
            );
        }

        sysfs_write(&udc_path, udc_name)?;

        let bound_udc = Self::udc_binding(gadget_name)?;
        if bound_udc != udc_name {
            return Err(format!(
                "Failed to bind gadget '{gadget_name}' to UDC '{udc_name}': UDC attribute contains '{bound_udc}'"
            )
            .into());
        }

        return Ok(());
    }

    pub fn disable(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let udc_path = Self::configfs_base_path(gadget_name).join(UDC_NODE);

        /* An already-unbound gadget is disabled, making this operation idempotent. */
        if Self::udc_binding(gadget_name)?.is_empty() {
            return Ok(());
        }

        sysfs_write(&udc_path, "\n")?;

        let bound_udc = Self::udc_binding(gadget_name)?;
        if !bound_udc.is_empty() {
            return Err(format!(
                "Failed to unbind gadget '{gadget_name}': UDC attribute still contains '{bound_udc}'"
            )
            .into());
        }

        return Ok(());
    }

    pub fn create(
        gadget_name: &str,
        id_vendor: u16,
        id_product: u16,
        manufacturer: &str,
        product: &str,
        serialnumber: &str,
        default_function: &str,
        configuration_description: &str,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if Self::configfs_base_path(gadget_name).exists() {
            //return Err(format!("Gadget already exists: {}", Self::configfs_base_path(gadget_name).display()).into());
            ConfigFsGadget::delete(gadget_name)?;
        }

        /* Create gadget */
        sysfs_mkdir(Self::configfs_base_path(gadget_name))?;
        sysfs_mkdir(
            Self::configfs_base_path(gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH),
        )?;

        /* Create default function */
        sysfs_mkdir(
            Self::configfs_base_path(gadget_name)
                .join(FUNCTIONS_PATH)
                .join(default_function),
        )?;

        if default_function.starts_with("ncm.") {
            let function_path = Self::configfs_base_path(gadget_name)
                .join(FUNCTIONS_PATH)
                .join(default_function);
            let (dev_addr, host_addr) = Self::stable_ethernet_addresses(serialnumber);
            sysfs_write(function_path.join(DEV_ADDR_NODE), &dev_addr)?;
            sysfs_write(function_path.join(HOST_ADDR_NODE), &host_addr)?;
        }

        /* Create configuration */
        sysfs_mkdir(
            Self::configfs_base_path(gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH),
        )?;
        sysfs_mkdir(
            Self::configfs_base_path(gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH),
        )?;
        sysfs_write(
            Self::configfs_base_path(gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(CONFIGURATION_NODE),
            configuration_description,
        )?;

        /* Link single function to configuration to expose this function when the gadget is enabled */
        sysfs_symlink(
            Self::configfs_base_path(gadget_name)
                .join(FUNCTIONS_PATH)
                .join(default_function),
            Self::configfs_base_path(gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(default_function),
        )?;

        /* Write properties */
        sysfs_write(
            Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE),
            format!("{id_vendor:#04x}").as_str(),
        )?;
        sysfs_write(
            Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE),
            format!("{id_product:#04x}").as_str(),
        )?;
        sysfs_write(
            Self::configfs_base_path(gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(MANUFACTURER_NODE),
            manufacturer,
        )?;
        sysfs_write(
            Self::configfs_base_path(gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(PRODUCT_NODE),
            product,
        )?;
        sysfs_write(
            Self::configfs_base_path(gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(SERIALNUMBER_NODE),
            serialnumber,
        )?;

        return Self::load(gadget_name);
    }

    pub fn load(gadget_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        if !Self::configfs_base_path(gadget_name).exists() {
            return Err(format!(
                "Gadget does not exists: {}",
                Self::configfs_base_path(gadget_name).display()
            )
            .into());
        }

        /* Load gadget */
        let udc = Self::udc_binding(gadget_name)?;
        let enabled = !udc.is_empty();
        let id_vendor = sysfs_read(Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE))?;
        let id_product = sysfs_read(Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE))?;

        return Ok(Self {
            name: gadget_name.to_string(),
            udc,
            id_vendor: u16::from_str_radix(id_vendor.trim_start_matches("0x"), 16)?,
            id_product: u16::from_str_radix(id_product.trim_start_matches("0x"), 16)?,
            manufacturer: sysfs_read(
                Self::configfs_base_path(gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(MANUFACTURER_NODE),
            )?,
            product: sysfs_read(
                Self::configfs_base_path(gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(PRODUCT_NODE),
            )?,
            serialnumber: sysfs_read(
                Self::configfs_base_path(gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(SERIALNUMBER_NODE),
            )?,
            enabled,
            configs: Self::discover_configurations(gadget_name),
            functions: Self::discover_functions(gadget_name),
        });
    }

    pub fn delete(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let bound_udc = Self::udc_binding(gadget_name)?;
        if !bound_udc.is_empty() {
            return Err(format!(
                "Cannot delete gadget '{gadget_name}' while it is bound to UDC '{bound_udc}'"
            )
            .into());
        }

        /* Remove configuration, linked functions, and configuration strings */
        for entry in dir_entries(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH)) {
            /* Configuration strings */
            sysfs_rm(
                Self::configfs_base_path(gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH),
            )?;

            /* Functions are symlinked into a configuration, remove them */
            if let Ok(subentries) = read_dir(
                Self::configfs_base_path(gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry),
            ) {
                for subentry in subentries
                    .into_iter()
                    .filter_map(Result::ok)
                    .collect::<Vec<DirEntry>>()
                {
                    if subentry.path().is_symlink() {
                        sysfs_rm(
                            Self::configfs_base_path(gadget_name)
                                .join(CONFIGS_PATH)
                                .join(&entry)
                                .join(subentry.path()),
                        )?;
                    }
                }
            }

            /* Configuration */
            sysfs_rm(
                Self::configfs_base_path(gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove functions */
        for entry in dir_entries(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH)) {
            sysfs_rm(
                Self::configfs_base_path(gadget_name)
                    .join(FUNCTIONS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove gadget strings */
        for entry in dir_entries(Self::configfs_base_path(gadget_name).join(STRINGS_PATH)) {
            sysfs_rm(
                Self::configfs_base_path(gadget_name)
                    .join(STRINGS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove gadget */
        sysfs_rm(Self::configfs_base_path(gadget_name))?;

        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_not_existing_gadget() {
        let result = ConfigFsGadget::load("non-existing-gadget");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Gadget does not exists:")
        );
    }

    #[test]
    fn stable_ncm_addresses_are_local_unicast() {
        let first = ConfigFsGadget::stable_ethernet_addresses("device-a");
        let again = ConfigFsGadget::stable_ethernet_addresses("device-a");
        let second = ConfigFsGadget::stable_ethernet_addresses("device-b");

        assert_eq!(first, again);
        assert_ne!(first, second);
        assert!(first.0.starts_with("02:"));
        assert!(first.1.starts_with("06:"));
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn properties() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("properties");

        /* Create gadget */
        let result = ConfigFsGadget::create(
            "properties",
            0x123,
            0x456,
            "manufacturer",
            "product",
            "serialnumber",
            "ncm.usb0",
            "configuration-description",
        );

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
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn create_existing_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create(
            "existing-gadget",
            0x123,
            0x456,
            "manufacturer",
            "product",
            "serialnumber",
            "ncm.usb0",
            "configuration-description",
        );

        /* Try to create the same gadget again */
        let result = ConfigFsGadget::create(
            "existing-gadget",
            0x123,
            0x456,
            "manufacturer",
            "product",
            "serialnumber",
            "ncm.usb0",
            "configuration-description",
        );
        assert!(result.is_ok());

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("existing-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn create_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("new-gadget");

        /* Create gadget */
        assert!(
            ConfigFsGadget::create(
                "new-gadget",
                0x123,
                0x456,
                "manufacturer",
                "product",
                "serialnumber",
                "ncm.usb0",
                "configuration-description"
            )
            .is_ok()
        );

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("new-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn load_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete("load-gadget");

        /* Create gadget */
        let _ = ConfigFsGadget::create(
            "load-gadget",
            0x123,
            0x456,
            "manufacturer",
            "product",
            "serialnumber",
            "ncm.usb0",
            "configuration-description",
        );

        /* Load gadget */
        let result = ConfigFsGadget::load("load-gadget");
        assert!(result.is_ok());
        assert_eq!(result.unwrap().name, "load-gadget");

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("load-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn delete_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create(
            "delete-gadget",
            0x123,
            0x456,
            "manufacturer",
            "product",
            "serialnumber",
            "ncm.usb0",
            "configuration-description",
        );

        /* Delete gadget */
        assert!(ConfigFsGadget::delete("delete-gadget").is_ok());
    }
}
