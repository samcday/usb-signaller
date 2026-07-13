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

use std::error::Error;
use std::path::PathBuf;

use crate::gadget::{ConfigFsGadget, discover_gadgets};
use crate::service::{service_start, service_stop};
use crate::sysfs::{sysfs_mount_functionfs, sysfs_read, sysfs_umount_functionfs};
use crate::utils::dir_entries;

const DEVICE_TREE_BASE_PATH: &str = "/proc/device-tree";
const MACHINE_ID_PATH: &str = "/etc/machine-id";
const SYSFS_CLASS_BASE_PATH: &str = "/sys/class";
const UDC_PATH: &str = "udc";
const COMPATIBLE_NODE: &str = "compatible";

const DEVELOPER_GADGET_NAME: &str = "usb-signaller-developer";
const TETHERING_GADGET_NAME: &str = "usb-signaller-tethering";
const MTP_GADGET_NAME: &str = "usb-signaller-mtp";
const ACCESSORY_GADGET_NAME: &str = "usb-signaller-accessory";

const DEVELOPER_SERVICE: &str = "usb-moded-developer-mode";
const TETHERING_SERVICE: &str = "usb-moded-tethering-mode";
const MTP_SERVICE: &str = "usb-moded-mtp-mode";
const MTP_FUNCTIONFS_PATH: &str = "/dev/mtp";

#[derive(Debug)]
pub struct UDC {
    pub name: String,
    pub enabled: bool,
    pub mode: UDCMode,
    pub gadget: Option<ConfigFsGadget>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UDCMode {
    Tethering,
    Developer,
    Charging,
    Netboot,
    MTP,
    Accessory,
    Unknown,
}

#[derive(Clone, Copy)]
struct GadgetDefinition {
    name: &'static str,
    vendor: &'static str,
    product: &'static str,
    id_vendor: u16,
    id_product: u16,
    default_function: &'static str,
    configuration_description: &'static str,
}

pub fn discover_udcs() -> Vec<String> {
    let mut udcs: Vec<String> = vec![];

    for entry in dir_entries(PathBuf::from(SYSFS_CLASS_BASE_PATH).join(UDC_PATH)) {
        udcs.push(entry);
    }

    return udcs;
}

impl UDC {
    fn stable_serialnumber(identity: &str) -> String {
        let mut hash = 0xcbf29ce484222325_u64;
        for byte in identity.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        format!("{hash:016x}")
    }

    fn device_serialnumber() -> Result<String, Box<dyn Error>> {
        if let Ok(machine_id) = sysfs_read(MACHINE_ID_PATH)
            && !machine_id.is_empty()
        {
            return Ok(Self::stable_serialnumber(&machine_id));
        }

        let compatible = sysfs_read(PathBuf::from(DEVICE_TREE_BASE_PATH).join(COMPATIBLE_NODE))?;
        let identity = compatible
            .split('\0')
            .next()
            .filter(|value| !value.is_empty())
            .unwrap_or("usb-signaller");
        Ok(Self::stable_serialnumber(identity))
    }

    fn owned_mode(gadget_name: &str) -> Option<UDCMode> {
        match gadget_name {
            DEVELOPER_GADGET_NAME => Some(UDCMode::Developer),
            TETHERING_GADGET_NAME => Some(UDCMode::Tethering),
            MTP_GADGET_NAME => Some(UDCMode::MTP),
            ACCESSORY_GADGET_NAME => Some(UDCMode::Accessory),
            _ => None,
        }
    }

    fn gadget_definition(mode: &UDCMode) -> Option<GadgetDefinition> {
        match mode {
            UDCMode::Developer => Some(GadgetDefinition {
                name: DEVELOPER_GADGET_NAME,
                vendor: "Linux Foundation",
                product: "NCM USB gadget (developer)",
                id_vendor: 0x1D6B,
                id_product: 0x0103,
                default_function: "ncm.usb0",
                configuration_description: "Developer mode",
            }),
            UDCMode::Tethering => Some(GadgetDefinition {
                name: TETHERING_GADGET_NAME,
                vendor: "Linux Foundation",
                product: "NCM USB gadget (tethering)",
                id_vendor: 0x1D6B,
                id_product: 0x0103,
                default_function: "ncm.usb0",
                configuration_description: "Tethering mode",
            }),
            UDCMode::MTP => Some(GadgetDefinition {
                name: MTP_GADGET_NAME,
                vendor: "Linux Foundation",
                product: "FunctionFS USB gadget (MTP)",
                id_vendor: 0x1D6B,
                id_product: 0x0105,
                default_function: "ffs.mtp",
                configuration_description: "MTP mode",
            }),
            UDCMode::Accessory => Some(GadgetDefinition {
                name: ACCESSORY_GADGET_NAME,
                vendor: "Google Inc.",
                product: "Android Open Accessory (accessory)",
                id_vendor: 0x18D1,
                id_product: 0x2D00,
                default_function: "ffs.accessory",
                configuration_description: "Accessory mode",
            }),
            UDCMode::Charging | UDCMode::Netboot | UDCMode::Unknown => None,
        }
    }

    fn stop_service_best_effort(service: &str) {
        if let Err(error) = service_stop(service) {
            eprintln!("Failed to stop userspace service '{service}': {error}");
        }
    }

    fn stop_owned_mode_resources(mode: &UDCMode) -> Result<(), Box<dyn Error>> {
        match mode {
            UDCMode::Developer => Self::stop_service_best_effort(DEVELOPER_SERVICE),
            UDCMode::Tethering => Self::stop_service_best_effort(TETHERING_SERVICE),
            UDCMode::MTP => {
                /* The FunctionFS daemon must release its endpoints before unmounting. */
                Self::stop_service_best_effort(MTP_SERVICE);
                sysfs_umount_functionfs(MTP_FUNCTIONFS_PATH)?;
            }
            UDCMode::Accessory | UDCMode::Charging | UDCMode::Netboot | UDCMode::Unknown => {}
        }

        return Ok(());
    }

    fn activate_owned_gadget(
        gadget_name: &str,
        mode: &UDCMode,
        udc_name: &str,
    ) -> Result<(), Box<dyn Error>> {
        match mode {
            UDCMode::Developer => {
                /* NCM gets its usable network-interface name only after binding. */
                ConfigFsGadget::enable(gadget_name, udc_name)?;
                service_start(DEVELOPER_SERVICE).map_err(|error| {
                    format!("Failed to start userspace service '{DEVELOPER_SERVICE}': {error}")
                })?;
            }
            UDCMode::Tethering => {
                /* NCM gets its usable network-interface name only after binding. */
                ConfigFsGadget::enable(gadget_name, udc_name)?;
                service_start(TETHERING_SERVICE).map_err(|error| {
                    format!("Failed to start userspace service '{TETHERING_SERVICE}': {error}")
                })?;
            }
            UDCMode::MTP => {
                /* FunctionFS must be populated by its daemon before the gadget is bound. */
                sysfs_mount_functionfs("mtp", MTP_FUNCTIONFS_PATH)?;
                service_start(MTP_SERVICE).map_err(|error| {
                    format!("Failed to start userspace service '{MTP_SERVICE}': {error}")
                })?;
                ConfigFsGadget::enable(gadget_name, udc_name)?;
            }
            UDCMode::Accessory => {
                ConfigFsGadget::enable(gadget_name, udc_name)?;
            }
            UDCMode::Charging | UDCMode::Netboot | UDCMode::Unknown => {
                return Err(format!("Cannot activate gadget for mode '{mode:?}'").into());
            }
        }

        return Ok(());
    }

    fn cleanup_owned_gadget(gadget_name: &str) -> Result<(), Box<dyn Error>> {
        let mode = Self::owned_mode(gadget_name)
            .ok_or_else(|| format!("Refusing to clean up foreign gadget '{gadget_name}'"))?;

        if !discover_gadgets()
            .iter()
            .any(|candidate| candidate == gadget_name)
        {
            return Ok(());
        }

        ConfigFsGadget::disable(gadget_name)?;
        Self::stop_owned_mode_resources(&mode)?;
        ConfigFsGadget::delete(gadget_name)?;

        return Ok(());
    }

    /// Remove every ConfigFS gadget owned by usb-signaller.
    ///
    /// All gadgets are unbound before any userspace resources are stopped, and
    /// all resources are stopped before any gadget is deleted. Gadgets with
    /// names outside usb-signaller's exact managed set are never touched.
    pub fn cleanup_owned_gadgets() -> Result<(), Box<dyn Error>> {
        let owned_gadgets = discover_gadgets()
            .into_iter()
            .filter_map(|name| Self::owned_mode(&name).map(|mode| (name, mode)))
            .collect::<Vec<(String, UDCMode)>>();

        /* Binding is the lifecycle authority: unbind every owned gadget first. */
        for (name, _) in &owned_gadgets {
            ConfigFsGadget::disable(name)?;
        }

        /* Services and FunctionFS may be torn down only after unbinding. */
        for (_, mode) in &owned_gadgets {
            Self::stop_owned_mode_resources(mode)?;
        }

        for (name, _) in &owned_gadgets {
            ConfigFsGadget::delete(name)?;
        }

        return Ok(());
    }

    pub fn set_mode(udc: Self, mode: UDCMode) -> Result<Self, Box<dyn Error>> {
        println!(
            "Setting mode of UDC {} from {:?} to {:?}",
            udc.name, udc.mode, mode
        );

        match mode {
            UDCMode::Unknown => return Err("Cannot set UDC to mode 'Unknown'".into()),
            UDCMode::Netboot => {
                return Err("Cannot set UDC to read-only mode 'Netboot'".into());
            }
            _ => {}
        }

        /* Refresh first so lifecycle decisions are based on the ConfigFS binding. */
        let udc = Self::load(&udc.name)?;

        if udc.mode == UDCMode::Netboot {
            eprintln!("Cannot change read-only mode: {:?}", udc.mode);
            return Ok(udc);
        }

        let old_owned_gadget = match udc.gadget.as_ref() {
            Some(gadget) => match Self::owned_mode(&gadget.name) {
                Some(old_mode) => Some((gadget.name.clone(), old_mode)),
                None => {
                    return Err(format!(
                        "UDC '{}' is controlled by foreign gadget '{}'; refusing to replace it",
                        udc.name, gadget.name
                    )
                    .into());
                }
            },
            None => None,
        };

        if mode == UDCMode::Charging {
            Self::cleanup_owned_gadgets()?;
            return Self::load(&udc.name);
        }

        if udc.mode == mode {
            if let Some(gadget) = &udc.gadget {
                println!(
                    "Already in requested mode: {:?}, ensuring its userspace service is active",
                    udc.mode
                );
                Self::activate_owned_gadget(&gadget.name, &mode, &udc.name)?;
                return Self::load(&udc.name);
            }

            return Ok(udc);
        }

        let definition = Self::gadget_definition(&mode)
            .ok_or_else(|| format!("Mode '{mode:?}' has no gadget definition"))?;

        /* Remove a stale, unbound instance of the requested owned gadget. */
        if discover_gadgets()
            .iter()
            .any(|candidate| candidate == definition.name)
        {
            let target_binding = ConfigFsGadget::udc_binding(definition.name)?;
            if !target_binding.is_empty() {
                return Err(format!(
                    "Requested gadget '{}' is already bound to UDC '{}'",
                    definition.name, target_binding
                )
                .into());
            }
            Self::cleanup_owned_gadget(definition.name)?;
        }

        let serialnumber = Self::device_serialnumber()?;

        println!("Creating new gadget with requested configuration");
        let new_gadget = match ConfigFsGadget::create(
            definition.name,
            definition.id_vendor,
            definition.id_product,
            definition.vendor,
            definition.product,
            &serialnumber,
            definition.default_function,
            definition.configuration_description,
        ) {
            Ok(gadget) => gadget,
            Err(error) => {
                let mut message = format!("Failed to create gadget '{}': {error}", definition.name);
                if let Err(cleanup_error) = Self::cleanup_owned_gadget(definition.name) {
                    message.push_str(&format!("; cleanup also failed: {cleanup_error}"));
                }
                return Err(message.into());
            }
        };

        /* Release the current owned gadget before claiming the UDC. */
        if let Some((old_name, old_mode)) = &old_owned_gadget {
            ConfigFsGadget::disable(old_name)?;
            if let Err(stop_error) = Self::stop_owned_mode_resources(old_mode) {
                let mut message =
                    format!("Failed to stop resources for old gadget '{old_name}': {stop_error}");
                if let Err(cleanup_error) = Self::cleanup_owned_gadget(&new_gadget.name) {
                    message.push_str(&format!("; new gadget cleanup failed: {cleanup_error}"));
                }
                if let Err(rollback_error) =
                    Self::activate_owned_gadget(old_name, old_mode, &udc.name)
                {
                    message.push_str(&format!("; old gadget rollback failed: {rollback_error}"));
                }
                return Err(message.into());
            }
        }

        println!("Activating new gadget: {}", new_gadget.name);
        if let Err(activation_error) =
            Self::activate_owned_gadget(&new_gadget.name, &mode, &udc.name)
        {
            let mut message = format!(
                "Failed to activate gadget '{}': {activation_error}",
                new_gadget.name
            );

            if let Err(cleanup_error) = Self::cleanup_owned_gadget(&new_gadget.name) {
                message.push_str(&format!("; cleanup also failed: {cleanup_error}"));
            }

            if let Some((old_name, old_mode)) = &old_owned_gadget
                && let Err(rollback_error) =
                    Self::activate_owned_gadget(old_name, old_mode, &udc.name)
            {
                message.push_str(&format!("; old gadget rollback failed: {rollback_error}"));
            }

            return Err(message.into());
        }

        /* The old gadget is known-owned and was successfully unbound above. */
        if let Some((old_name, _)) = old_owned_gadget {
            println!("Removing old gadget: {old_name}");
            ConfigFsGadget::delete(&old_name)?;
        }

        return Self::load(&udc.name);
    }

    pub fn load(udc_name: &str) -> Result<Self, Box<dyn Error>> {
        let udc_path = PathBuf::from(SYSFS_CLASS_BASE_PATH)
            .join(UDC_PATH)
            .join(udc_name);
        if !udc_path.exists() {
            return Err(format!("UDC does not exist: {}", udc_path.display()).into());
        }

        let mut gadget: Option<ConfigFsGadget> = None;

        /* A gadget's UDC attribute is authoritative, independent of link state. */
        for gadget_name in discover_gadgets() {
            if ConfigFsGadget::udc_binding(&gadget_name)? != udc_name {
                continue;
            }

            if let Some(ref existing) = gadget {
                return Err(format!(
                    "Multiple gadgets ('{}' and '{}') claim UDC '{udc_name}'",
                    existing.name, gadget_name
                )
                .into());
            }

            gadget = Some(ConfigFsGadget::load(&gadget_name)?);
        }

        let enabled = gadget.is_some();
        let mode = gadget
            .as_ref()
            .and_then(|bound_gadget| Self::owned_mode(&bound_gadget.name))
            .unwrap_or(if enabled {
                UDCMode::Unknown
            } else {
                UDCMode::Charging
            });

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
    fn owned_mode_requires_an_exact_gadget_name() {
        assert_eq!(
            UDC::owned_mode("usb-signaller-developer"),
            Some(UDCMode::Developer)
        );
        assert_eq!(
            UDC::owned_mode("usb-signaller-tethering"),
            Some(UDCMode::Tethering)
        );
        assert_eq!(UDC::owned_mode("usb-signaller-mtp"), Some(UDCMode::MTP));
        assert_eq!(
            UDC::owned_mode("usb-signaller-accessory"),
            Some(UDCMode::Accessory)
        );

        assert_eq!(UDC::owned_mode("usb-signaller"), None);
        assert_eq!(UDC::owned_mode("usb-signaller-developer-old"), None);
        assert_eq!(UDC::owned_mode("foreign-ncm-gadget"), None);
    }

    #[test]
    fn gadget_definitions_round_trip_through_owned_names() {
        for mode in [
            UDCMode::Developer,
            UDCMode::Tethering,
            UDCMode::MTP,
            UDCMode::Accessory,
        ] {
            let definition = UDC::gadget_definition(&mode).unwrap();
            assert_eq!(UDC::owned_mode(definition.name), Some(mode));
        }

        assert!(UDC::gadget_definition(&UDCMode::Charging).is_none());
        assert!(UDC::gadget_definition(&UDCMode::Netboot).is_none());
        assert!(UDC::gadget_definition(&UDCMode::Unknown).is_none());
    }

    #[test]
    fn serialnumber_hash_is_stable_without_exposing_identity() {
        let serial = UDC::stable_serialnumber("712715da8a724d8bb64d7548fbe6211d");
        assert_eq!(
            serial,
            UDC::stable_serialnumber("712715da8a724d8bb64d7548fbe6211d")
        );
        assert_ne!(serial, "712715da8a724d8bb64d7548fbe6211d");
        assert_eq!(serial.len(), 16);
    }

    #[test]
    #[ignore = "Requires hardware with an UDC, use ./scripts/run-tests"]
    fn load_udc() {
        let names = discover_udcs();
        let udc = UDC::load(names.first().unwrap());
        assert!(udc.is_ok());
    }
}
