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

