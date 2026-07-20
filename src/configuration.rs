use anyhow::Result;
use serde::Deserialize;
use std::fs;
use uapi_config::SearchDirectories;

#[derive(Debug, Deserialize)]
pub struct Configuration {
    main: MainConfiguration,
}

#[derive(Debug, Deserialize)]
struct MainConfiguration {
    default_mode: String,
}

impl Configuration {
    fn read() -> Result<Self> {
        let files = SearchDirectories::modern_system()
            .with_project("usb-signaller")
            .with_file_name("usb-signaller.toml")
            .find_files(Some(".toml"))?;

        for (path, _file) in files {
            println!("Parsing configuration file: {}", path.display());
            return Ok(toml::from_str(fs::read_to_string(path)?.as_str())?);
        }

        eprintln!("❌ No configuration file found");
        return Err(anyhow::anyhow!("No configuration file found"));
    }

    pub fn get_default_mode() -> Result<String> {
        match Self::read() {
            Ok(config) => return Ok(config.main.default_mode),
            Err(err) => {
                eprintln!("⚠️  Unable to read default mode: {err:?}");
                return Err(err);
            }
        }
    }
}
