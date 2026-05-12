use std::io::{Read, Write};
use std::fs::{File, create_dir_all, remove_file, remove_dir};
use std::os::unix::fs::symlink;
use std::path::Path;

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

pub fn sysfs_symlink<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> Result<(), Box<dyn std::error::Error>> {
    let from = from.as_ref();
    let to = to.as_ref();

    if !from.exists() {
        return Err(format!("Origin path does not exists: {}, cannot create symlink.", from.display()).into());
    }

    if to.exists() {
        return Err(format!("Destination path already exists: {}, cannot create symlink.", to.display()).into());
    }

    symlink(from, to)?;

    Ok(())
}

pub fn sysfs_mkdir<P: AsRef<Path>>(path: P) -> Result<(), Box<dyn std::error::Error>> {
    let path = path.as_ref();

    if path.exists() {
        return Err(format!("Path already exists: {}, cannot create directory.", path.display()).into());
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
        assert!(result.unwrap_err().to_string().contains("Path does not exists:"));
    }

    #[test]
    fn symlink_origin_path_non_existing() {
        let result = sysfs_symlink("/path/does/not/exists", "test");
        assert!(result.unwrap_err().to_string().contains("Origin path does not exists:"));
    }

    #[test]
    fn rm_path_non_existing() {
        let result = sysfs_rm("/path/does/not/exists");
        assert!(result.unwrap_err().to_string().contains("Path does not exists:"));
    }

    #[test]
    fn symlink_destination_path_already_exists() {
        let result = sysfs_symlink("/sys", "/home");
        assert!(result.unwrap_err().to_string().contains("Destination path already exists:"));
    }

    #[test]
    fn mkdir_path_already_exists() {
        let result = sysfs_mkdir("/sys");
        assert!(result.unwrap_err().to_string().contains("Path already exists:"));
    }
}

