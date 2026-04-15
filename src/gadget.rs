use crate::sysfs::{sysfs_read, sysfs_write, sysfs_mkdir, sysfs_symlink, sysfs_rm};
use std::path::PathBuf;
use std::fs::read_dir;
use std::fs::DirEntry;

const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const UDC_PATH: &str = "udc";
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

pub struct ConfigFsGadget {
    pub udc: String,
    pub id_vendor: String,
    pub id_product: String,
    pub manufacturer: String,
    pub product: String,
    pub serialnumber: String,
    pub enabled: bool,
    pub configs: Vec<ConfigFsGadgetConfiguration>,
    pub functions: Vec<ConfigFsGadgetFunction>
}

pub struct ConfigFsGadgetConfiguration {
    pub name: String,
    pub configuration: String,
    pub functions: Vec<ConfigFsGadgetFunction>
}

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

    pub fn change_configuration(_function: ConfigFsGadgetFunction) {
        /* Disable gadget through unbinding */
        
        /* Remove all configurations */

        /* Symlink function as new active configuration */

        /* Enable gadget through binding */
    }

    pub fn enable(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let udcs = discover_udcs();

        if let Some(udc) = udcs.first() {
            sysfs_write(Self::configfs_base_path(gadget_name).join(UDC_NODE), udc)?;
        }

        return Ok(())
    }

    pub fn disable(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        sysfs_write(Self::configfs_base_path(gadget_name).join(UDC_NODE), "")?;

        return Ok(())
    }

    pub fn create(gadget_name: &str, id_vendor: &str, id_product: &str, manufacturer: &str, product: &str, serialnumber: &str, default_function: &str, configuration_description: &str) -> Result<Self, Box<dyn std::error::Error>> {
        if Self::configfs_base_path(gadget_name).exists() {
            return Err(format!("Gadget already exists: {}", Self::configfs_base_path(gadget_name).display()).into());
        }

        /* Create gadget */
        println!("Creating gadget");
        sysfs_mkdir(Self::configfs_base_path(gadget_name))?;
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH))?;

        /* Create default function */
        println!("Creating function");
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(default_function))?;

        /* Create configuration */
        println!("Creating configuration");
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH))?;
        sysfs_mkdir(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(STRINGS_PATH).join(LANGUAGE_PATH))?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(STRINGS_PATH).join(LANGUAGE_PATH).join(CONFIGURATION_NODE), configuration_description)?;

        /* Link single function to configuration to expose this function when the gadget is enabled */
        println!("Symlinking configuration");
        sysfs_symlink(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(default_function), Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(default_function))?;

        /* Write properties */
        println!("Writing properties...");
        sysfs_write(Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE), id_vendor)?;
        sysfs_write(Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE), id_product)?;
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

        return Ok(Self {
            udc: udc,
            id_vendor: sysfs_read(Self::configfs_base_path(gadget_name).join(ID_VENDOR_NODE))?,
            id_product: sysfs_read(Self::configfs_base_path(gadget_name).join(ID_PRODUCT_NODE))?,
            manufacturer: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(MANUFACTURER_NODE))?,
            product: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(PRODUCT_NODE))?,
            serialnumber: sysfs_read(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH).join(SERIALNUMBER_NODE))?,
            enabled: enabled,
            configs: Self::discover_configurations(gadget_name),
            functions: Self::discover_functions(gadget_name)
        })
    }

    pub fn delete(gadget_name: &str) -> Result<(), Box<dyn std::error::Error>> {
        let default_function = "ncm.usb0";

        /* Unlink function from configuration */
        /* TODO: iterate over all symlinks */
        sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(default_function))?;

        /* Remove config strings */
        /* TODO: iterate over all languages */
        sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH).join(STRINGS_PATH).join(LANGUAGE_PATH))?;

        /* Remove configuration */
        /* TODO: iterate over all configurations */
        sysfs_rm(Self::configfs_base_path(gadget_name).join(CONFIGS_PATH).join(DEFAULT_CONFIG_PATH))?;

        /* Remove functions */
        /* TODO: iterate over all functions */
        sysfs_rm(Self::configfs_base_path(gadget_name).join(FUNCTIONS_PATH).join(default_function))?;

        /* Remove gadget strings */
        /* TODO: iterate over all languages */
        sysfs_rm(Self::configfs_base_path(gadget_name).join(STRINGS_PATH).join(LANGUAGE_PATH))?;

        /* Remove gadget */
        sysfs_rm(Self::configfs_base_path(gadget_name))?;

        return Ok(())
    }
}
