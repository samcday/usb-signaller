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

use crate::configuration::{Configuration, is_owned_gadget};
use crate::gadget::ConfigFsGadget;
use crate::gadget::discover_gadgets;
use crate::policy::check_replaceable;
use crate::service::{service_start, service_stop};
use crate::sysfs::{sysfs_mount_functionfs, sysfs_read, sysfs_umount_functionfs, sysfs_write};
use crate::sysroot::SysRoot;
use crate::utils::dir_entries;
use std::path::PathBuf;

const NET_PATH: &str = "net";
const IPV4_PATH: &str = "ipv4";
const FORWARD_NODE: &str = "ip_forward";
const UDC_PATH: &str = "udc";
const STATE_NODE: &str = "state";
const FUNCTION_NODE: &str = "function";
const GADGET_UDC_NODE: &str = "UDC";
const COMPATIBLE_NODE: &str = "compatible";
const DEFAULT_SERIALNUMBER: &str = "usb-signaller";

#[derive(Debug)]
pub struct UDC {
    pub name: String,
    pub enabled: bool,
    pub mode: UDCMode,
    /* Name of the configfs gadget bound to this UDC, even when it cannot be parsed */
    pub bound_gadget: Option<String>,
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
    MassStorage,
    CdRom,
    Unknown,
}

pub fn discover_udcs(sys: &SysRoot) -> Vec<String> {
    let mut udcs: Vec<String> = vec![];

    for entry in dir_entries(sys.class(UDC_PATH)) {
        udcs.push(entry);
    }

    return udcs;
}

impl UDC {
    fn detect_netboot_mode() -> bool {
        /* Netboot hook creates /dev/nbd0 and starts a NBD client */
        return PathBuf::from("/dev/nbd0").exists();
    }

    fn detect_tethering_mode(sys: &SysRoot) -> anyhow::Result<bool> {
        /* Tethering mode enables IP forwarding */
        let state = sysfs_read(
            sys.proc_sys()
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

    fn is_enabled(sys: &SysRoot, udc_name: &str) -> anyhow::Result<bool> {
        let state = sysfs_read(sys.class(UDC_PATH).join(udc_name).join(STATE_NODE))?;
        if state == "attached" || state == "not attached" {
            return Ok(false);
        } else {
            return Ok(true);
        }
    }

    /*
     * Serial number for usb-signaller's own gadgets: the first device tree
     * 'compatible' entry, or a fixed string on systems without a device tree.
     */
    fn serial_number(sys: &SysRoot) -> String {
        if let Ok(compatible) = sysfs_read(sys.device_tree().join(COMPATIBLE_NODE))
            && let Some(first) = compatible.split('\0').find(|entry| !entry.is_empty())
        {
            return first.to_string();
        }

        println!("ℹ️  No device tree compatible found, using serial number {DEFAULT_SERIALNUMBER}");
        return DEFAULT_SERIALNUMBER.to_string();
    }

    pub fn set_mode(
        sys: &SysRoot,
        udc: Self,
        mode: UDCMode,
        config: &Configuration,
    ) -> anyhow::Result<Self> {
        println!(
            "Setting mode of UDC {} from {:?} to {:?}",
            udc.name, udc.mode, mode
        );

        /* Never replace a declared gadget, or a foreign one that must be preserved */
        if let Some(gadget) = &udc.bound_gadget {
            check_replaceable(config, &udc.name, gadget)?;
        }

        /* Prevent setting the same mode */
        if udc.mode == mode {
            eprintln!(
                "⚠️  Already in requested mode: {:?}, ignoring request",
                udc.mode
            );
            let new_udc = UDC::load(sys, &udc.name)?;
            return Ok(new_udc);
        }

        /* Check if we are in readonly mode such as Netboot to prevent changing mode */
        if udc.mode == UDCMode::Netboot {
            eprintln!("⚠️  Cannot change read-only mode: {:?}", udc.mode);
            return Err(anyhow::anyhow!(
                "Cannot change read-only mode {:?}",
                udc.mode
            ));
        }

        /*
         * The accessory gadget would be created but never enabled, since
         * nothing starts its FunctionFS daemon. Refuse it before the current
         * gadget is touched.
         */
        if mode == UDCMode::Accessory {
            return Err(anyhow::anyhow!("Mode {mode:?} is not supported"));
        }

        /* Prepare mode switch by creating new gadget with all configuration */
        println!("Preparing gadget mode switch");
        let name;
        let serialnumber = Self::serial_number(sys);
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
                if let Some(gadget) = udc.bound_gadget {
                    /*
                     * Services: ignore errors since these services might
                     * not be running when starting up. Errors are logged.
                     */
                    match udc.mode {
                        UDCMode::Developer => {
                            let _ = service_stop("usb-signaller-developer-mode");
                        }
                        UDCMode::Tethering => {
                            let _ = service_stop("usb-signaller-tethering-mode");
                        }
                        UDCMode::MTP => {
                            /* FunctionFS requires to stop the daemon first after which an umount may happen */
                            let _ = service_stop("usb-signaller-mtp-mode");
                            let _ = sysfs_umount_functionfs("/dev/mtp");
                        }
                        _ => {
                            println!("No service needs to be ended for mode {mode:?}");
                        }
                    }

                    /* Gadget */
                    let _ = ConfigFsGadget::disable(sys, gadget.as_str());
                    ConfigFsGadget::delete(sys, gadget.as_str())?;
                }

                return UDC::load(sys, &udc.name);
            }
            /* Mass storage (disk) and CD-ROM share the same mass_storage
             * gadget, like Developer and Tethering share the NCM gadget; they
             * differ only in the LUN 'cdrom' flag written below. The backing
             * image comes from the [mass_storage] config section, so bail out
             * early here if it is not set. */
            UDCMode::MassStorage | UDCMode::CdRom => {
                config.storage_path()?;
                name = "usb-signaller-mass-storage";
                vendor = "Linux Foundation";
                product = "Mass Storage USB gadget";
                id_vendor = 0x1D6B; /* Linux Foundation */
                id_product = 0x0104; /* Multifunction Composite / storage */
                default_function = "mass_storage.0";
                configuration_description = "Mass storage mode";
            }
            UDCMode::Unknown => {
                return Err(anyhow::anyhow!("Cannot set UDC to mode 'Unknown'"));
            }
            UDCMode::Netboot => {
                return Err(anyhow::anyhow!("Cannot set UDC to readonly mode 'Netboot'"));
            }
        }

        /* Create new gadget with new configuration */
        println!("Creating new gadget with requested configuration");
        let new_gadget = ConfigFsGadget::create(
            sys,
            name,
            id_vendor,
            id_product,
            vendor,
            product,
            &serialnumber,
            default_function,
            configuration_description,
        )?;

        /* If all preparations went well, disable current gadget and enable new one */
        println!("Disabling current active gadget");
        if let Some(ref gadget) = udc.bound_gadget {
            /*
             * Services: ignore errors since these services might
             * not be running when starting up. Errors are logged.
             */
            match udc.mode {
                UDCMode::Developer => {
                    let _ = service_stop("usb-signaller-developer-mode");
                }
                UDCMode::Tethering => {
                    let _ = service_stop("usb-signaller-tethering-mode");
                }
                UDCMode::MTP => {
                    /* FunctionFS requires to stop the daemon first after which an umount may happen */
                    let _ = service_stop("usb-signaller-mtp-mode");
                    let _ = sysfs_umount_functionfs("/dev/mtp");
                }
                _ => {
                    println!("No service needs to be ended for mode {mode:?}");
                }
            }

            /* Disable gadget, if necessary */
            let _ = ConfigFsGadget::disable(sys, gadget.as_str());
        }

        /* If we get to this point, the new gadget is activated, remove the old gadget */
        if let Some(gadget) = udc.bound_gadget {
            println!("Removing old gadget: {gadget}");
            ConfigFsGadget::delete(sys, gadget.as_str())?;
        }

        /* Launch userspace services needed for gadget */
        println!("Launching userspace services and enable new gadget");
        match mode {
            UDCMode::Developer => {
                /* Enable gadget first */
                match ConfigFsGadget::enable(sys, new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!(
                            "❌ Failed to enable gadget: {} ({:?})",
                            new_gadget.name, error
                        );
                        let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                        ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                        return Err(anyhow::anyhow!(
                            "Failed to enable gadget {}: {error:?}",
                            new_gadget.name
                        ));
                    }
                };

                /* Start userspace service */
                if let Ok(()) = service_start("usb-signaller-developer-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("❌ Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                    ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                    return Err(anyhow::anyhow!(
                        "Failed to start userspace service usb-signaller-developer-mode for gadget {}",
                        new_gadget.name
                    ));
                }
            }
            UDCMode::Tethering => {
                /* Enable gadget first */
                match ConfigFsGadget::enable(sys, new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!(
                            "❌ Failed to enable gadget: {} ({:?})",
                            new_gadget.name, error
                        );
                        let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                        ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                        return Err(anyhow::anyhow!(
                            "Failed to enable gadget {}: {error:?}",
                            new_gadget.name
                        ));
                    }
                };

                /* Start userspace service */
                if let Ok(()) = service_start("usb-signaller-tethering-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("❌ Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                    ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                    return Err(anyhow::anyhow!(
                        "Failed to start userspace service usb-signaller-tethering-mode for gadget {}",
                        new_gadget.name
                    ));
                }
            }
            UDCMode::MTP => {
                /* FunctionFS requires to mount first before the daemon starts */
                if let Ok(()) = sysfs_mount_functionfs("mtp", "/dev/mtp") {
                    println!("Gadget FunctionFS mounted: {}", new_gadget.name);
                } else {
                    eprintln!("❌ Failed to mount gadget FunctionFS: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                    ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                    return Err(anyhow::anyhow!(
                        "Failed to mount FunctionFS at /dev/mtp for gadget {}",
                        new_gadget.name
                    ));
                }

                /* Start userspace service */
                if let Ok(()) = service_start("usb-signaller-mtp-mode") {
                    println!("Gadget userspace service started: {}", new_gadget.name);
                } else {
                    eprintln!("❌ Failed to start userspace service: {}", new_gadget.name);
                    let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                    ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                    return Err(anyhow::anyhow!(
                        "Failed to start userspace service usb-signaller-mtp-mode for gadget {}",
                        new_gadget.name
                    ));
                }

                /* Enable gadget now */
                match ConfigFsGadget::enable(sys, new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!(
                            "❌ Failed to enable gadget: {} ({:?})",
                            new_gadget.name, error
                        );
                        /* Stop userspace service */
                        let _ = service_stop("usb-signaller-mtp-mode");

                        /* Unmount FunctionFS again */
                        let _ = sysfs_umount_functionfs("/dev/mtp");

                        /* Remove new gadget */
                        let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                        ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                        return Err(anyhow::anyhow!(
                            "Failed to enable gadget {}: {error:?}",
                            new_gadget.name
                        ));
                    }
                };
            }
            UDCMode::MassStorage | UDCMode::CdRom => {
                /*
                 * Configure the LUN backing file. cdrom/ro/removable must be
                 * written before 'file', which activates the LUN. The image
                 * comes from the config; CD-ROM mode differs from plain mass
                 * storage only by the 'cdrom' flag.
                 */
                let image = config.storage_path()?;
                let cdrom = mode == UDCMode::CdRom;
                let lun = sys
                    .gadget(new_gadget.name.as_str())
                    .join("functions")
                    .join("mass_storage.0")
                    .join("lun.0");

                let configure = || -> anyhow::Result<()> {
                    sysfs_write(lun.join("cdrom"), if cdrom { "1" } else { "0" })?;
                    sysfs_write(lun.join("ro"), "1")?;
                    sysfs_write(lun.join("removable"), "1")?;
                    /* Setting the file last exposes the medium read-only */
                    sysfs_write(lun.join("file"), image.as_str())?;
                    Ok(())
                };

                if let Err(error) = configure() {
                    eprintln!("Failed to configure mass storage LUN: {error:?}");
                    let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                    ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                    return Err(anyhow::anyhow!(
                        "Failed to configure mass storage LUN: {error:?}"
                    ));
                }

                /* Enable gadget */
                match ConfigFsGadget::enable(sys, new_gadget.name.as_str(), &udc.name) {
                    Ok(()) => println!("Gadget enabled: {}", new_gadget.name),
                    Err(error) => {
                        eprintln!("Failed to enable gadget: {} ({:?})", new_gadget.name, error);
                        let _ = ConfigFsGadget::disable(sys, new_gadget.name.as_str());
                        ConfigFsGadget::delete(sys, new_gadget.name.as_str())?;
                        return Err(anyhow::anyhow!(
                            "Failed to enable gadget {}: {error:?}",
                            new_gadget.name
                        ));
                    }
                };
            }
            _ => {
                println!("No service needs to be started for mode {mode:?}");
            }
        }

        /* Update UDC structure */
        let new_udc = UDC::load(sys, &udc.name)?;

        return Ok(new_udc);
    }

    /*
     * Name of the configfs gadget bound to a UDC. The UDC's 'function'
     * attribute holds the bound gadget driver's name, which configfs sets to
     * the gadget directory name. Fall back to scanning every gadget's UDC
     * attribute, skipping gadgets that cannot be read.
     */
    pub fn bound_gadget_name(sys: &SysRoot, udc_name: &str) -> Option<String> {
        if let Ok(function) = sysfs_read(sys.class(UDC_PATH).join(udc_name).join(FUNCTION_NODE)) {
            if function.is_empty() {
                return None;
            }
            if sys.gadget(&function).is_dir() {
                return Some(function);
            }
        }

        for gadget in discover_gadgets(sys) {
            if let Ok(udc) = sysfs_read(sys.gadget(&gadget).join(GADGET_UDC_NODE))
                && udc == udc_name
            {
                return Some(gadget);
            }
        }

        return None;
    }

    /* (UDC, gadget) for every UDC that has a configfs gadget bound */
    pub fn bound_gadgets(sys: &SysRoot) -> Vec<(String, String)> {
        let mut bound = vec![];

        for udc in discover_udcs(sys) {
            if let Some(gadget) = Self::bound_gadget_name(sys, &udc) {
                bound.push((udc, gadget));
            }
        }

        return bound;
    }

    /* Mode of an enabled gadget, from the first function linked in its first configuration */
    fn detect_mode(sys: &SysRoot, gadget: &ConfigFsGadget) -> anyhow::Result<UDCMode> {
        let Some(function) = gadget
            .configs
            .first()
            .and_then(|config| config.functions.first())
        else {
            if is_owned_gadget(&gadget.name) {
                eprintln!(
                    "❌ Cannot determine mode for gadget {}: no linked function",
                    gadget.name
                );
            } else {
                println!(
                    "ℹ️  Mode of gadget {} unknown: no linked function",
                    gadget.name
                );
            }
            return Ok(UDCMode::Unknown);
        };

        /* USB Ethernet NCM gadget */
        if function.name.starts_with("ncm.") {
            /* Tethering mode allows IP forwarding such as using mobile data */
            if Self::detect_tethering_mode(sys)? {
                return Ok(UDCMode::Tethering);
            /* Netboot enforces the USB port into an readonly state */
            } else if Self::detect_netboot_mode() {
                return Ok(UDCMode::Netboot);
            }
            /* Developer mode only allows local data transfer */
            return Ok(UDCMode::Developer);
        /* USB FunctionFS MTP gadget */
        } else if function.name.starts_with("ffs.mtp") {
            return Ok(UDCMode::MTP);
        /* USB FunctionFS Accessory gadget */
        } else if function.name.starts_with("ffs.accessory") {
            return Ok(UDCMode::Accessory);
        /* USB mass-storage gadget: disk vs CD-ROM is told apart by
         * the LUN 'cdrom' flag, not by any kept state. */
        } else if function.name.starts_with("mass_storage.") {
            let cdrom = sysfs_read(
                sys.gadget(&gadget.name)
                    .join("functions")
                    .join(&function.name)
                    .join("lun.0")
                    .join("cdrom"),
            )
            .map(|v| v.trim() == "1")
            .unwrap_or(false);
            if cdrom {
                return Ok(UDCMode::CdRom);
            }
            return Ok(UDCMode::MassStorage);
        }

        /*
         * An error only for usb-signaller's own gadgets. A gadget someone
         * else built, for example in an initramfs, may link any function
         * first; adoption reads a declared gadget's mode from all its links.
         */
        if is_owned_gadget(&gadget.name) {
            eprintln!(
                "❌ Cannot determine mode for gadget function {}",
                function.name
            );
        } else {
            println!(
                "ℹ️  Mode of gadget {} unknown: it is not usb-signaller's own and links {} first",
                gadget.name, function.name
            );
        }
        return Ok(UDCMode::Unknown);
    }

    pub fn load(sys: &SysRoot, udc_name: &str) -> anyhow::Result<Self> {
        let mut mode = UDCMode::Charging;
        let mut gadget = None;

        /* UDC is enabled when not 'attached' or 'not attached', for example: 'configured' */
        let enabled = Self::is_enabled(sys, udc_name)?;

        /* Find the gadget bound to the UDC; a gadget that cannot be parsed is still bound */
        let bound_gadget = Self::bound_gadget_name(sys, udc_name);
        if let Some(name) = &bound_gadget {
            match ConfigFsGadget::load(sys, name) {
                Ok(entry) => {
                    if entry.udc != udc_name {
                        eprintln!(
                            "⚠️  Gadget {name} is bound to UDC {udc_name} but its UDC attribute reads '{}'",
                            entry.udc
                        );
                    }
                    if entry.enabled {
                        mode = Self::detect_mode(sys, &entry)?;
                    }
                    gadget = Some(entry);
                }
                Err(err) => {
                    eprintln!("⚠️  Cannot read gadget {name} bound to UDC {udc_name}: {err:?}");
                    mode = UDCMode::Unknown;
                }
            }
        }

        return Ok(Self {
            name: udc_name.to_string(),
            enabled,
            mode,
            bound_gadget,
            gadget,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::TempRoot;
    use crate::sysroot::fixture::SysFixture;

    fn config(contents: &str) -> Configuration {
        let root = TempRoot::new("udc-config");
        root.write("etc/usb-signaller/usb-signaller.toml", contents);
        return Configuration::load_with_root(Some(&root.path));
    }

    #[test]
    fn load_finds_the_bound_gadget_through_the_function_attribute() {
        let fixture = SysFixture::new("udc-function");
        fixture.add_udc("udc0", "configured", Some("smoo"));
        fixture.add_gadget(
            "usb-signaller-developer",
            "",
            true,
            &["ncm.usb0"],
            &["ncm.usb0"],
        );
        fixture.add_gadget(
            "smoo",
            "udc0",
            true,
            &["ffs.smoo", "ncm.usb0"],
            &["ffs.smoo"],
        );

        let udc = UDC::load(&fixture.sys, "udc0").unwrap();
        assert!(udc.enabled);
        assert_eq!(udc.bound_gadget.as_deref(), Some("smoo"));
        assert_eq!(udc.gadget.unwrap().name, "smoo");
        /* ffs.smoo is not a mode function */
        assert_eq!(udc.mode, UDCMode::Unknown);
        assert_eq!(
            UDC::bound_gadgets(&fixture.sys),
            vec![("udc0".to_string(), "smoo".to_string())]
        );
    }

    #[test]
    fn load_tolerates_gadgets_it_cannot_parse() {
        let fixture = SysFixture::new("udc-unparseable");
        fixture.add_udc("udc0", "configured", Some("initrd"));
        /* No strings at all: ConfigFsGadget::load fails */
        fixture.add_gadget("initrd", "udc0", false, &["acm.GS0"], &["acm.GS0"]);
        fixture.add_gadget("other", "", false, &[], &[]);

        let udc = UDC::load(&fixture.sys, "udc0").unwrap();
        assert_eq!(udc.bound_gadget.as_deref(), Some("initrd"));
        assert!(udc.gadget.is_none());
        assert_eq!(udc.mode, UDCMode::Unknown);
    }

    #[test]
    fn load_does_not_index_a_gadget_without_linked_functions() {
        let fixture = SysFixture::new("udc-no-link");
        fixture.add_udc("udc0", "configured", Some("g1"));
        fixture.add_gadget("g1", "udc0", true, &["acm.GS0"], &[]);

        let udc = UDC::load(&fixture.sys, "udc0").unwrap();
        assert_eq!(udc.mode, UDCMode::Unknown);
        assert_eq!(udc.gadget.unwrap().configs[0].functions.len(), 0);
    }

    #[test]
    fn load_falls_back_to_scanning_gadgets() {
        let fixture = SysFixture::new("udc-scan");
        /* No 'function' attribute */
        fixture.add_udc("udc0", "configured", None);
        fixture.add_gadget("broken", "", false, &[], &[]);
        fixture.add_gadget(
            "usb-signaller-tethering",
            "udc0",
            true,
            &["ncm.usb0"],
            &["ncm.usb0"],
        );
        fixture.set_ip_forward(true);

        let udc = UDC::load(&fixture.sys, "udc0").unwrap();
        assert_eq!(udc.bound_gadget.as_deref(), Some("usb-signaller-tethering"));
        assert_eq!(udc.mode, UDCMode::Tethering);
    }

    #[test]
    fn load_without_a_bound_gadget_is_charging() {
        let fixture = SysFixture::new("udc-free");
        fixture.add_udc("udc0", "not attached", Some(""));
        fixture.add_gadget("g1", "", true, &["acm.GS0"], &["acm.GS0"]);

        let udc = UDC::load(&fixture.sys, "udc0").unwrap();
        assert!(!udc.enabled);
        assert_eq!(udc.bound_gadget, None);
        assert_eq!(udc.mode, UDCMode::Charging);
        assert!(UDC::bound_gadgets(&fixture.sys).is_empty());
    }

    fn assert_refused(config: &Configuration, class: &str) {
        let fixture = SysFixture::new("udc-refuse");
        fixture.add_udc("udc0", "configured", Some("smoo"));
        fixture.add_gadget("smoo", "udc0", true, &["ffs.smoo"], &["ffs.smoo"]);

        for mode in [UDCMode::Developer, UDCMode::Charging, UDCMode::Unknown] {
            let udc = UDC::load(&fixture.sys, "udc0").unwrap();
            let error = UDC::set_mode(&fixture.sys, udc, mode, config).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("UDC udc0 is held by {class} gadget smoo; not replacing it")
            );
        }

        /* Nothing was written */
        assert!(!fixture.exists("sys/kernel/config/usb_gadget/usb-signaller-developer"));
        assert_eq!(
            fixture.read("sys/kernel/config/usb_gadget/smoo/UDC"),
            "udc0\n"
        );
        assert!(fixture.exists("sys/kernel/config/usb_gadget/smoo/configs/c.1/ffs.smoo"));
    }

    #[test]
    fn set_mode_never_replaces_a_declared_gadget() {
        assert_refused(
            &config("[gadget.smoo]\npinned_functions = [\"ffs.smoo\"]\n"),
            "declared",
        );
    }

    #[test]
    fn set_mode_never_replaces_a_preserved_foreign_gadget() {
        assert_refused(
            &config("[main]\nforeign_gadgets = \"preserve\"\n"),
            "foreign",
        );
    }

    #[test]
    fn set_mode_never_replaces_a_foreign_gadget_with_a_broken_configuration() {
        let config = config("[gadget.smoo]\npinned_function = [\"ffs.smoo\"]\n");
        assert!(config.is_broken());
        assert_refused(&config, "foreign");
    }

    #[test]
    fn serial_number_is_the_first_compatible_entry() {
        let fixture = SysFixture::new("serial-dt");
        fixture.set_compatible("google,sargo\0qcom,sdm670\0");
        assert_eq!(UDC::serial_number(&fixture.sys), "google,sargo");
    }

    #[test]
    fn serial_number_without_device_tree() {
        let fixture = SysFixture::new("serial-no-dt");
        assert_eq!(UDC::serial_number(&fixture.sys), DEFAULT_SERIALNUMBER);
        fixture.set_compatible("");
        assert_eq!(UDC::serial_number(&fixture.sys), DEFAULT_SERIALNUMBER);
    }

    #[test]
    #[ignore = "Requires hardware with an UDC, use ./scripts/run-tests"]
    fn load_udc() {
        let sys = SysRoot::default();
        let names = discover_udcs(&sys);
        let udc = UDC::load(&sys, names.first().unwrap());
        assert!(udc.is_ok());
    }
}
