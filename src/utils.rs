use std::path::PathBuf;
use std::fs::{DirEntry,read_dir};

pub fn dir_entries(path: PathBuf) -> Vec<String> {
    let mut dir_entries: Vec<String> = vec!();

    if let Ok(entries) = read_dir(path) {
        for entry in entries.into_iter().filter_map(Result::ok).collect::<Vec<DirEntry>>() {
            if let Some(dir_entry) = entry.path().file_name() {
                if let Some(name) = dir_entry.to_str() {
                    dir_entries.push(String::from(name));
                }
            }
        }
    }

    return dir_entries;
}
