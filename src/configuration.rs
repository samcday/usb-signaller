use std::fs;
use serde::Deserialize;
use uapi_config::{SearchDirectories};
use anyhow::Result;

#[derive(Debug, Deserialize)]
pub struct Configuration {
    main: MainConfiguration
}

#[derive(Debug, Deserialize)]
struct MainConfiguration {
    default_mode: String
}

impl Configuration {
    fn read() -> Result<Self> {
        let files = SearchDirectories::modern_system()
            .with_project("usb-signaller")
            .find_files("usb-signaller.toml")?;

        for (path, _file) in files {
            println!("Parsing configuration file: {}", path.display());
            return Ok(toml::from_str(fs::read_to_string(path)?.as_str())?);
        }

        return Err(anyhow::anyhow!("No configuration file found"));
    }

    pub fn get_default_mode() -> Result<String> {
        let config = Self::read()?;    
        return Ok(config.main.default_mode);
    }
}
