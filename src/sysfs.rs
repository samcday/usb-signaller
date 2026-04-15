use std::io::{Read, Write};
use std::fs::{File, create_dir_all, remove_file, remove_dir};
use std::os::unix::fs::symlink;
use std::path::Path;

pub fn sysfs_read<P: AsRef<Path>>(path: P) -> Result<String, Box<dyn std::error::Error>> {
    let path = path.as_ref();

    if !path.exists() {
        return Err(format!("Path does not exist: {}, cannot read.", path.display()).into());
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
        return Err(format!("Origin path does not exist: {}, cannot create symlink.", from.display()).into());
    }

    if to.exists() {
        return Err(format!("Destination path already exist: {}, cannot create symlink.", to.display()).into());
    }

    println!("Symlinking from {} to {}", from.display(), to.display());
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
        return Err(format!("Path does not exist: {}, cannot remove.", path.display()).into());
    }

    println!("Removing path: {}", path.display());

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
