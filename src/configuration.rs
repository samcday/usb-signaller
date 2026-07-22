use anyhow::Result;
use serde::Deserialize;
use std::fs;
use uapi_config::SearchDirectories;

#[derive(Debug, Deserialize, Default)]
pub struct Configuration {
    main: Option<MainConfiguration>,
    mass_storage: Option<MassStorageConfiguration>,
}

#[derive(Debug, Deserialize, Default)]
struct MainConfiguration {
    default_mode: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct MassStorageConfiguration {
    /* Backing image exposed by mass_storage_mode / cdrom_mode. */
    storage_path: Option<String>,
}

impl Configuration {
    fn read() -> Result<Self> {
        let main_config_files = SearchDirectories::classic_system()
            .with_project("usb-signaller")
            .with_file_name("usb-signaller.toml")
            .find_files(Some(".toml"))?;
        let files = main_config_files.chain(
            SearchDirectories::classic_system()
                .with_project("usb-signaller")
                .find_files(".toml")?,
        );

        /* Accumulate merged state with mutable, initialized defaults */
        let mut merged_main = MainConfiguration::default();
        let mut merged_mass_storage = MassStorageConfiguration::default();
        let mut found = false;

        for (path, _file) in files {
            found = true;
            println!("Parsing configuration file: {}", path.display());
            let raw = fs::read_to_string(&path)?;
            let parsed: Configuration = toml::from_str(&raw)?;

            if let Some(main_section) = parsed.main {
                merged_main.default_mode = main_section.default_mode;
            }
            if let Some(mass_storage_section) = parsed.mass_storage {
                merged_mass_storage.storage_path = mass_storage_section.storage_path;
            }
        }

        if !found {
            eprintln!("❌ No configuration file found");
            return Err(anyhow::anyhow!("No configuration file found"));
        }

        return Ok(Configuration {
            main: Some(merged_main),
            mass_storage: Some(merged_mass_storage),
        });
    }

    pub fn get_default_mode() -> Result<String> {
        match Self::read() {
            Ok(config) => match config.main {
                Some(main) => match main.default_mode {
                    Some(mode) => return Ok(mode),
                    None => {
                        eprintln!("⚠️  Default mode not present in config");
                        Err(anyhow::anyhow!("Default mode not present in configuration"))
                    }
                },
                None => {
                    eprintln!("⚠️  [main] section missing from config");
                    Err(anyhow::anyhow!("[main] section missing from configuration"))
                }
            },
            Err(err) => {
                eprintln!("⚠️  Unable to read default mode: {err:?}");
                Err(err)
            }
        }
    }

    /* Backing image for mass_storage_mode / cdrom_mode, from [mass_storage]. */
    pub fn get_storage_path() -> Result<String> {
        match Self::read() {
            Ok(config) => match config.mass_storage {
                Some(mass_storage) => match mass_storage.storage_path {
                    Some(path) => return Ok(path),
                    None => {
                        eprintln!("⚠️  storage_path not present in config");
                        Err(anyhow::anyhow!(
                            "storage_path not present in configuration"
                        ))
                    }
                },
                None => {
                    eprintln!("⚠️  [mass_storage] section missing from config");
                    Err(anyhow::anyhow!(
                        "[mass_storage] section missing from configuration"
                    ))
                }
            },
            Err(err) => {
                eprintln!("⚠️  Unable to read storage path: {err:?}");
                Err(err)
            }
        }
    }
}
