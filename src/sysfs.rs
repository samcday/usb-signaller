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

use std::fs::{File, create_dir_all, remove_dir, remove_file};
use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn sysfs_mount_functionfs(
    function: &str,
    path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    /* Cannot mount if FunctionFS was already mounted before */
    if PathBuf::from(path).join("ep0").exists() {
        eprintln!("FunctionFS already mounted at: {path}, cannot mount");

        /* Maybe the mount dir still exists, try to remove it */
        if PathBuf::from(path).exists() {
            eprintln!("Cleaning up mount directory...");
            let _ = sysfs_rm(PathBuf::from(path));
        }

        return Ok(());
    }

    /* Create directory for mounting, ignore error as it might already exist */
    let _ = sysfs_mkdir(PathBuf::from(path));

    /* Perform actual mount */
    let result_mount = Command::new("mount")
        .args([
            "-o",
            "mode=0770,uid=0,gid=10000",
            "-t",
            "functionfs",
            function,
            path,
        ])
        .output();
    if result_mount.is_err() || !result_mount?.status.success() {
        return Err(format!("Unable to mount FunctionFS at: {path}").into());
    }

    return Ok(());
}

pub fn sysfs_umount_functionfs(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    /* Cannot unmount if FunctionFS was not mounted before */
    if !PathBuf::from(path).join("ep0").exists() {
        eprintln!("FunctionFS not mounted at: {path}, cannot unmount");

        /* Maybe the mount dir still exists, try to remove it */
        if PathBuf::from(path).exists() {
            eprintln!("Cleaning up mount directory...");
            let _ = sysfs_rm(PathBuf::from(path));
        }

        return Ok(());
    }

    /* Umount */
    let result_umount = Command::new("umount").args([path]).output();
    if result_umount.is_err() || !result_umount?.status.success() {
        return Err(format!("Unable to umount FunctionFS at: {path}").into());
    }

    /* Remove mount directory */
    let result_rm = sysfs_rm(PathBuf::from(path));
    if result_rm.is_err() {
        return Err(format!("Unable to remove FunctionFS mount directory: {path}").into());
    }

    return Ok(());
}

pub fn sysfs_read<P: AsRef<Path>>(path: P) -> Result<String, Box<dyn std::error::Error>> {
    let path = path.as_ref();

    if !path.exists() {
        return Err(format!("Path does not exists: {}, cannot read.", path.display()).into());
    }

    let mut file = File::open(path)?;
    let mut contents = String::new();

    file.read_to_string(&mut contents)?;

    Ok(contents.trim().to_string())
}

pub fn sysfs_write<P: AsRef<Path>>(path: P, value: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = File::create(path)?;
    file.write_all(value.as_bytes())?;

    Ok(())
}

pub fn sysfs_symlink<P: AsRef<Path>, Q: AsRef<Path>>(
    from: P,
    to: Q,
) -> Result<(), Box<dyn std::error::Error>> {
    let from = from.as_ref();
    let to = to.as_ref();

    if !from.exists() {
        return Err(format!(
            "Origin path does not exists: {}, cannot create symlink.",
            from.display()
        )
        .into());
    }

    if to.exists() {
        return Err(format!(
            "Destination path already exists: {}, cannot create symlink.",
            to.display()
        )
        .into());
    }

    symlink(from, to)?;

    Ok(())
}

pub fn sysfs_mkdir<P: AsRef<Path>>(path: P) -> Result<(), Box<dyn std::error::Error>> {
    let path = path.as_ref();

    if path.exists() {
        return Err(format!(
            "Path already exists: {}, cannot create directory.",
            path.display()
        )
        .into());
    }

    create_dir_all(path)?;

    Ok(())
}

pub fn sysfs_rm<P: AsRef<Path>>(path: P) -> Result<(), Box<dyn std::error::Error>> {
    let path = path.as_ref();

    if !path.exists() {
        return Err(format!("Path does not exists: {}, cannot remove.", path.display()).into());
    }

    if path.is_symlink() {
        remove_file(path)?;
    } else if path.is_dir() {
        remove_dir(path)?;
    } else if path.is_file() {
        remove_file(path)?;
    } else {
        unreachable!();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_path_non_existing() {
        let result = sysfs_read("/path/does/not/exists");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Path does not exists:")
        );
    }

    #[test]
    fn symlink_origin_path_non_existing() {
        let result = sysfs_symlink("/path/does/not/exists", "test");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Origin path does not exists:")
        );
    }

    #[test]
    fn rm_path_non_existing() {
        let result = sysfs_rm("/path/does/not/exists");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Path does not exists:")
        );
    }

    #[test]
    fn symlink_destination_path_already_exists() {
        let result = sysfs_symlink("/sys", "/home");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Destination path already exists:")
        );
    }

    #[test]
    fn mkdir_path_already_exists() {
        let result = sysfs_mkdir("/sys");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Path already exists:")
        );
    }
}
