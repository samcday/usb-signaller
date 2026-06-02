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

use std::path::PathBuf;
use std::process::Command;

pub fn service_start(service: &str) -> Result<(), Box<dyn std::error::Error>> {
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

pub fn service_stop(service: &str) -> Result<(), Box<dyn std::error::Error>> {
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

