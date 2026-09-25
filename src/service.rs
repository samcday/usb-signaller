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

/*
 * Starting and stopping mode services and unmounting FunctionFS, behind a
 * trait so the adopted-gadget transaction can be tested without an init
 * system.
 */
pub trait ModeServices: Send + Sync {
    fn start(&self, service: &str) -> anyhow::Result<()>;
    fn stop(&self, service: &str) -> anyhow::Result<()>;
    fn umount_functionfs(&self, path: &str) -> anyhow::Result<()>;
}

/* The init system of the running system */
pub struct SystemServices;

impl ModeServices for SystemServices {
    fn start(&self, service: &str) -> anyhow::Result<()> {
        return service_start(service);
    }

    fn stop(&self, service: &str) -> anyhow::Result<()> {
        return service_stop(service);
    }

    fn umount_functionfs(&self, path: &str) -> anyhow::Result<()> {
        return crate::sysfs::sysfs_umount_functionfs(path);
    }
}

#[cfg(test)]
pub mod fake {
    use super::ModeServices;
    use crate::configfs::fake::FakeConfigFs;
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    /*
     * Records every call as "start <service>", "stop <service>" or
     * "umount <path>". With logged(), every call also goes into the
     * configfs fake's numbered log, so tests see services and configfs
     * calls in one order and can fail a service call like any other.
     */
    #[derive(Default)]
    pub struct FakeServices {
        pub calls: Mutex<Vec<String>>,
        /* Services whose start fails */
        pub failing: Mutex<BTreeSet<String>>,
        log: Option<FakeConfigFs>,
    }

    impl FakeServices {
        pub fn logged(fs: &FakeConfigFs) -> Self {
            return Self {
                log: Some(fs.clone()),
                ..Self::default()
            };
        }

        fn call(&self, call: String) -> anyhow::Result<()> {
            self.calls.lock().unwrap().push(call.clone());
            if let Some(fs) = &self.log {
                fs.service(&call)
                    .map_err(|err| anyhow::anyhow!("{call} failed: {err}"))?;
            }
            return Ok(());
        }

        pub fn calls(&self) -> Vec<String> {
            return self.calls.lock().unwrap().clone();
        }

        pub fn clear(&self) {
            self.calls.lock().unwrap().clear();
        }

        pub fn fail_start(&self, service: &str) {
            self.failing.lock().unwrap().insert(service.to_string());
        }
    }

    impl ModeServices for FakeServices {
        fn start(&self, service: &str) -> anyhow::Result<()> {
            self.call(format!("start {service}"))?;
            if self.failing.lock().unwrap().contains(service) {
                return Err(anyhow::anyhow!(
                    "Failed to start systemd service: {service}"
                ));
            }
            return Ok(());
        }

        fn stop(&self, service: &str) -> anyhow::Result<()> {
            return self.call(format!("stop {service}"));
        }

        fn umount_functionfs(&self, path: &str) -> anyhow::Result<()> {
            return self.call(format!("umount {path}"));
        }
    }
}
