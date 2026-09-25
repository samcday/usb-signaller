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
use crate::sysroot::SysRoot;
use crate::utils::dir_entries;
use std::fs::DirEntry;
use std::fs::read_dir;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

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

pub fn discover_gadgets(sys: &SysRoot) -> Vec<String> {
    let mut gadgets: Vec<String> = vec![];

    for entry in dir_entries(sys.usb_gadget()) {
        gadgets.push(entry);
    }

    return gadgets;
}

impl ConfigFsGadget {
    fn configfs_base_path(sys: &SysRoot, name: &str) -> PathBuf {
        return sys.gadget(name);
    }

    fn discover_functions(sys: &SysRoot, gadget_name: &str) -> Vec<ConfigFsGadgetFunction> {
        let mut functions: Vec<ConfigFsGadgetFunction> = vec![];

        for entry in dir_entries(Self::configfs_base_path(sys, gadget_name).join(FUNCTIONS_PATH)) {
            functions.push(ConfigFsGadgetFunction {
                name: entry.to_string(),
            })
        }

        return functions;
    }

    fn discover_configurations(
        sys: &SysRoot,
        gadget_name: &str,
    ) -> Vec<ConfigFsGadgetConfiguration> {
        let mut configurations: Vec<ConfigFsGadgetConfiguration> = vec![];

        for entry in dir_entries(Self::configfs_base_path(sys, gadget_name).join(CONFIGS_PATH)) {
            let functions: Vec<ConfigFsGadgetFunction> = Self::discover_functions(sys, gadget_name)
                .into_iter()
                .filter_map(|f| {
                    Self::configfs_base_path(sys, gadget_name)
                        .join(CONFIGS_PATH)
                        .join(&entry)
                        .join(&f.name)
                        .exists()
                        .then_some(f)
                })
                .collect::<Vec<ConfigFsGadgetFunction>>();
            let Ok(configuration) = sysfs_read(
                Self::configfs_base_path(sys, gadget_name)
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

    fn wait_for_state(sys: &SysRoot, udc_name: &str, state: &str) -> anyhow::Result<()> {
        for _n in 1..30 {
            thread::sleep(Duration::from_millis(100));
            let value = sysfs_read(sys.class(UDC_PATH).join(udc_name).join(STATE_NODE))?;
            if value == state {
                return Ok(());
            }
        }

        return Err(anyhow::anyhow!(
            "Enabling/Disabling gadget failed, UDC did not enter '{state}' mode after 3s"
        ));
    }

    pub fn enable(sys: &SysRoot, gadget_name: &str, udc_name: &str) -> anyhow::Result<()> {
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name).join(UDC_NODE),
            udc_name,
        )?;

        /*
         * Block until UDC enters 'configured' mode before considered enabled,
         * allow escaping when cable is unplugged.
         */
        match Self::wait_for_state(sys, udc_name, "configured") {
            Ok(()) => {
                println!("UDC entered 'configured' state");
            }
            Err(_error) => {
                println!(
                    "Gadget enabled but not operational: UDC did not enter 'configured' state if cable is unplugged, assuming success"
                );
            }
        };

        return Ok(());
    }

    pub fn disable(sys: &SysRoot, gadget_name: &str) -> anyhow::Result<()> {
        let udc_name = sysfs_read(Self::configfs_base_path(sys, gadget_name).join(UDC_NODE))?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name).join(UDC_NODE),
            "\n",
        )?;

        /* Block until UDC enters 'not attached' mode before gadget is considered disabled */
        Self::wait_for_state(sys, &udc_name, "not attached")?;

        return Ok(());
    }

    pub fn create(
        sys: &SysRoot,
        gadget_name: &str,
        id_vendor: u16,
        id_product: u16,
        manufacturer: &str,
        product: &str,
        serialnumber: &str,
        default_function: &str,
        configuration_description: &str,
    ) -> anyhow::Result<Self> {
        if Self::configfs_base_path(sys, gadget_name).exists() {
            //return Err(format!("Gadget already exists: {}", Self::configfs_base_path(sys, gadget_name).display()).into());
            ConfigFsGadget::delete(sys, gadget_name)?;
        }

        /* Create gadget */
        sysfs_mkdir(Self::configfs_base_path(sys, gadget_name))?;
        sysfs_mkdir(
            Self::configfs_base_path(sys, gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH),
        )?;

        /* Create default function */
        sysfs_mkdir(
            Self::configfs_base_path(sys, gadget_name)
                .join(FUNCTIONS_PATH)
                .join(default_function),
        )?;

        /* Create configuration */
        sysfs_mkdir(
            Self::configfs_base_path(sys, gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH),
        )?;
        sysfs_mkdir(
            Self::configfs_base_path(sys, gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH),
        )?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(CONFIGURATION_NODE),
            configuration_description,
        )?;

        /* Link single function to configuration to expose this function when the gadget is enabled */
        sysfs_symlink(
            Self::configfs_base_path(sys, gadget_name)
                .join(FUNCTIONS_PATH)
                .join(default_function),
            Self::configfs_base_path(sys, gadget_name)
                .join(CONFIGS_PATH)
                .join(DEFAULT_CONFIG_PATH)
                .join(default_function),
        )?;

        /* Write properties */
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name).join(ID_VENDOR_NODE),
            format!("{id_vendor:#04x}").as_str(),
        )?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name).join(ID_PRODUCT_NODE),
            format!("{id_product:#04x}").as_str(),
        )?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(MANUFACTURER_NODE),
            manufacturer,
        )?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(PRODUCT_NODE),
            product,
        )?;
        sysfs_write(
            Self::configfs_base_path(sys, gadget_name)
                .join(STRINGS_PATH)
                .join(LANGUAGE_PATH)
                .join(SERIALNUMBER_NODE),
            serialnumber,
        )?;

        return Self::load(sys, gadget_name);
    }

    pub fn load(sys: &SysRoot, gadget_name: &str) -> anyhow::Result<Self> {
        if !Self::configfs_base_path(sys, gadget_name).exists() {
            return Err(anyhow::anyhow!(
                "Gadget does not exists: {}",
                Self::configfs_base_path(sys, gadget_name).display()
            ));
        }

        /* Load gadget */
        let udc = sysfs_read(Self::configfs_base_path(sys, gadget_name).join(UDC_NODE))?;
        let enabled = !udc.is_empty();
        let id_vendor =
            sysfs_read(Self::configfs_base_path(sys, gadget_name).join(ID_VENDOR_NODE))?;
        let id_product =
            sysfs_read(Self::configfs_base_path(sys, gadget_name).join(ID_PRODUCT_NODE))?;

        return Ok(Self {
            name: gadget_name.to_string(),
            udc,
            id_vendor: u16::from_str_radix(id_vendor.trim_start_matches("0x"), 16)?,
            id_product: u16::from_str_radix(id_product.trim_start_matches("0x"), 16)?,
            manufacturer: sysfs_read(
                Self::configfs_base_path(sys, gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(MANUFACTURER_NODE),
            )?,
            product: sysfs_read(
                Self::configfs_base_path(sys, gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(PRODUCT_NODE),
            )?,
            serialnumber: sysfs_read(
                Self::configfs_base_path(sys, gadget_name)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH)
                    .join(SERIALNUMBER_NODE),
            )?,
            enabled,
            configs: Self::discover_configurations(sys, gadget_name),
            functions: Self::discover_functions(sys, gadget_name),
        });
    }

    pub fn delete(sys: &SysRoot, gadget_name: &str) -> anyhow::Result<()> {
        /* Remove configuration, linked functions, and configuration strings */
        for entry in dir_entries(Self::configfs_base_path(sys, gadget_name).join(CONFIGS_PATH)) {
            /* Configuration strings */
            sysfs_rm(
                Self::configfs_base_path(sys, gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry)
                    .join(STRINGS_PATH)
                    .join(LANGUAGE_PATH),
            )?;

            /* Functions are symlinked into a configuration, remove them */
            if let Ok(subentries) = read_dir(
                Self::configfs_base_path(sys, gadget_name)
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
                            Self::configfs_base_path(sys, gadget_name)
                                .join(CONFIGS_PATH)
                                .join(&entry)
                                .join(subentry.path()),
                        )?;
                    }
                }
            }

            /* Configuration */
            sysfs_rm(
                Self::configfs_base_path(sys, gadget_name)
                    .join(CONFIGS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove functions */
        for entry in dir_entries(Self::configfs_base_path(sys, gadget_name).join(FUNCTIONS_PATH)) {
            sysfs_rm(
                Self::configfs_base_path(sys, gadget_name)
                    .join(FUNCTIONS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove gadget strings */
        for entry in dir_entries(Self::configfs_base_path(sys, gadget_name).join(STRINGS_PATH)) {
            sysfs_rm(
                Self::configfs_base_path(sys, gadget_name)
                    .join(STRINGS_PATH)
                    .join(&entry),
            )?;
        }

        /* Remove gadget */
        sysfs_rm(Self::configfs_base_path(sys, gadget_name))?;

        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_not_existing_gadget() {
        let result = ConfigFsGadget::load(&SysRoot::default(), "non-existing-gadget");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Gadget does not exists:")
        );
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn properties() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete(&SysRoot::default(), "properties");

        /* Create gadget */
        let result = ConfigFsGadget::create(
            &SysRoot::default(),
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
        assert!(ConfigFsGadget::delete(&SysRoot::default(), "properties").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn create_existing_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create(
            &SysRoot::default(),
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
            &SysRoot::default(),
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
        assert!(ConfigFsGadget::delete(&SysRoot::default(), "existing-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn create_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete(&SysRoot::default(), "new-gadget");

        /* Create gadget */
        assert!(
            ConfigFsGadget::create(
                &SysRoot::default(),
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
        assert!(ConfigFsGadget::delete(&SysRoot::default(), "new-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn load_gadget() {
        /* Delete gadget in case it exists */
        let _ = ConfigFsGadget::delete(&SysRoot::default(), "load-gadget");

        /* Create gadget */
        let _ = ConfigFsGadget::create(
            &SysRoot::default(),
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
        let result = ConfigFsGadget::load(&SysRoot::default(), "load-gadget");
        assert!(result.is_ok());
        assert_eq!(result.unwrap().name, "load-gadget");

        /* Delete gadget */
        assert!(ConfigFsGadget::delete(&SysRoot::default(), "load-gadget").is_ok());
    }

    #[test]
    #[ignore = "Requires libcomposite kernel module, use ./scripts/run-tests"]
    fn delete_gadget() {
        /* Create gadget */
        let _ = ConfigFsGadget::create(
            &SysRoot::default(),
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
        assert!(ConfigFsGadget::delete(&SysRoot::default(), "delete-gadget").is_ok());
    }
}
