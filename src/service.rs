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

use anyhow;
use std::path::PathBuf;
use std::process::Command;

fn service_run(service: &str, command: &str) -> anyhow::Result<()> {
    let result;

    /* Systemd */
    if PathBuf::from("/usr/bin/systemctl").exists() {
        result = Command::new("systemctl").args([command, service]).output();
        if result.is_err() || !result?.status.success() {
            return Err(anyhow::anyhow!(
                "Failed to start systemd service: {service}"
            ));
        }
    /* OpenRC */
    } else if PathBuf::from("/sbin/rc-service").exists() {
        result = Command::new("rc-service").args([service, command]).output();
        if result.is_err() || !result?.status.success() {
            return Err(anyhow::anyhow!("Failed to start OpenRC service: {service}"));
        }
    } else {
        return Err(anyhow::anyhow!(
            "Unsupported init system, cannot start service"
        ));
    }

    return Ok(());
}

pub fn service_start(service: &str) -> anyhow::Result<()> {
    return service_run(service, "start");
}

pub fn service_stop(service: &str) -> anyhow::Result<()> {
    return service_run(service, "stop");
}
