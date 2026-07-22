use std::fs::{DirEntry, read_dir};
use std::path::PathBuf;

use crate::udc::UDCMode;

pub fn udcmode_to_string(mode: UDCMode) -> &'static str {
    let result = match mode {
        UDCMode::Developer => "developer_mode",
        UDCMode::Tethering => "tethering_mode",
        UDCMode::Charging => "charging_only",
        UDCMode::MTP => "mtp_ffs_mode",
        UDCMode::Accessory => "aoa_ffs_mode",
        UDCMode::MassStorage => "mass_storage_mode",
        UDCMode::CdRom => "cdrom_mode",
        UDCMode::Netboot => "netboot_mode",
        UDCMode::Unknown => "unknown_mode",
    };

    if mode == UDCMode::Unknown {
        eprintln!("Unknown UDC Mode!");
    }

    return result;
}

pub fn string_to_udcmode(mode: &str) -> UDCMode {
    let result = match mode {
        "developer_mode" => UDCMode::Developer,
        "tethering_mode" => UDCMode::Tethering,
        "charging_only" => UDCMode::Charging,
        "mtp_ffs_mode" => UDCMode::MTP,
        "aoa_ffs_mode" => UDCMode::Accessory,
        "mass_storage_mode" => UDCMode::MassStorage,
        "cdrom_mode" => UDCMode::CdRom,
        "netboot_mode" => UDCMode::Netboot,
        "unknown_mode" => UDCMode::Unknown,
        _ => UDCMode::Unknown,
    };

    if result == UDCMode::Unknown {
        eprintln!("Unknown UDC Mode!");
    }

    return result;
}

pub fn dir_entries(path: PathBuf) -> Vec<String> {
    let mut dir_entries: Vec<String> = vec![];

    if let Ok(entries) = read_dir(path) {
        for entry in entries
            .into_iter()
            .filter_map(Result::ok)
            .collect::<Vec<DirEntry>>()
        {
            if let Some(dir_entry) = entry.path().file_name()
                && let Some(name) = dir_entry.to_str()
            {
                dir_entries.push(String::from(name));
            }
        }
    }

    return dir_entries;
}
