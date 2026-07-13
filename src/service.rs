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

use std::path::Path;
use std::process::Command;

fn service_run(service: &str, command: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (init_system, program, arguments) = if Path::new("/run/systemd/system").is_dir() {
        ("systemd", "systemctl", [command, service])
    } else if Path::new("/run/openrc").is_dir() {
        ("OpenRC", "rc-service", [service, command])
    } else {
        return Err(
            format!("Unsupported init system, cannot {command} service '{service}'").into(),
        );
    };

    let output = Command::new(program).args(arguments).output()?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        return Err(format!(
            "Failed to {command} {init_system} service '{service}'{}{}",
            if detail.is_empty() { "" } else { ": " },
            detail
        )
        .into());
    }

    Ok(())
}

pub fn service_start(service: &str) -> Result<(), Box<dyn std::error::Error>> {
    return service_run(service, "start");
}

pub fn service_stop(service: &str) -> Result<(), Box<dyn std::error::Error>> {
    return service_run(service, "stop");
}
