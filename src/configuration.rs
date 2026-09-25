use serde::Deserialize;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use uapi_config::SearchDirectories;

const PROJECT_NAME: &str = "usb-signaller";
const MAIN_FILE_NAME: &str = "usb-signaller.toml";
const DROPIN_SUFFIX: &str = ".toml";

/*
 * UAPI.6 search directories, lowest precedence first: the vendor ships
 * configuration in /usr/lib, ephemeral configuration (for example written by
 * an initramfs) lives in /run and the administrator overrides in /etc.
 * uapi-config's classic_system() uses /var/run instead of /run, which only
 * works where /var/run is a symlink and /var is already mounted.
 */
pub const SEARCH_DIRECTORIES: [&str; 3] = ["/usr/lib", "/run", "/etc"];

/* Modes accepted by set_mode(), and therefore by default_mode */
pub const MODE_NAMES: [&str; 8] = [
    "developer_mode",
    "tethering_mode",
    "charging_only",
    "mtp_ffs_mode",
    "aoa_ffs_mode",
    "mass_storage_mode",
    "cdrom_mode",
    "host_mode",
];

/* One configuration file as written on disk, every key optional */
#[derive(Debug, Deserialize, Default)]
struct RawConfiguration {
    main: Option<RawMainConfiguration>,
    mass_storage: Option<RawMassStorageConfiguration>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMainConfiguration {
    default_mode: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMassStorageConfiguration {
    /* Backing image exposed by mass_storage_mode / cdrom_mode. */
    storage_path: Option<String>,
}

/* A merged value together with the file that set it */
#[derive(Debug, Clone, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum ConfigState {
    /* All files parsed and validated, or no file present at all */
    #[default]
    Ok,
    /*
     * A file could not be read, parsed or validated. Nothing from any file is
     * used: the daemon runs with defaults and fails closed.
     */
    Broken {
        path: Option<PathBuf>,
        error: String,
    },
}

/*
 * The merged configuration. It is read once at startup and never changes
 * afterwards, so every consumer sees the same values.
 */
#[derive(Debug, Clone, Default)]
pub struct Configuration {
    state: ConfigState,
    files: Vec<PathBuf>,
    default_mode: Option<Sourced<String>>,
    storage_path: Option<Sourced<String>>,
}

pub fn is_mode_name(mode: &str) -> bool {
    return MODE_NAMES.contains(&mode);
}

fn search_directories(root: Option<&Path>) -> anyhow::Result<SearchDirectories<'static>> {
    let directories: SearchDirectories<'static> = SEARCH_DIRECTORIES
        .iter()
        .map(|directory| Cow::Borrowed(Path::new(*directory)))
        .collect();

    return match root {
        Some(root) => Ok(directories.chroot(root).map_err(|err| {
            anyhow::anyhow!("invalid configuration root {}: {err}", root.display())
        })?),
        None => Ok(directories),
    };
}

/* Quote a value the way TOML expects it */
fn toml_string(value: &str) -> String {
    return toml::Value::String(value.to_string()).to_string();
}

impl Configuration {
    /* Read the system configuration */
    pub fn load() -> Self {
        return Self::load_with_root(None);
    }

    /* Read the system configuration without progress messages, for --print-config */
    pub fn load_quietly() -> Self {
        return Self::read_all(None, false);
    }

    /*
     * Read the configuration below 'root' instead of '/', for example
     * <root>/etc/usb-signaller/usb-signaller.toml. Used by tests.
     */
    pub fn load_with_root(root: Option<&Path>) -> Self {
        return Self::read_all(root, true);
    }

    fn read_all(root: Option<&Path>, verbose: bool) -> Self {
        let mut configuration = Self::default();

        if let Err((path, err)) = configuration.read(root, verbose) {
            match &path {
                Some(path) => {
                    eprintln!("❌ Configuration file {} is broken: {err}", path.display())
                }
                None => eprintln!("❌ Configuration is broken: {err}"),
            }

            /* Fail closed: forget every value that was merged before the error */
            return Self {
                state: ConfigState::Broken {
                    path,
                    error: format!("{err}"),
                },
                files: configuration.files,
                ..Self::default()
            };
        }

        if verbose && configuration.files.is_empty() {
            println!("ℹ️  No configuration file found, using defaults");
        }

        return configuration;
    }

    fn read(
        &mut self,
        root: Option<&Path>,
        verbose: bool,
    ) -> Result<(), (Option<PathBuf>, anyhow::Error)> {
        let main_config_files = search_directories(root)
            .map_err(|err| (None, err))?
            .with_project(PROJECT_NAME)
            .with_file_name(MAIN_FILE_NAME)
            .find_files(Some(DROPIN_SUFFIX))
            .map_err(|err| {
                (
                    None,
                    anyhow::anyhow!("searching configuration files: {err}"),
                )
            })?;
        let project_files = search_directories(root)
            .map_err(|err| (None, err))?
            .with_project(PROJECT_NAME)
            .find_files(DROPIN_SUFFIX)
            .map_err(|err| {
                (
                    None,
                    anyhow::anyhow!("searching configuration files: {err}"),
                )
            })?;

        /* Main file, then its drop-ins, then project drop-ins: later files win */
        for (path, mut file) in main_config_files.chain(project_files) {
            if verbose {
                println!("Parsing configuration file: {}", path.display());
            }
            self.files.push(path.clone());

            let mut raw = String::new();
            file.read_to_string(&mut raw)
                .map_err(|err| (Some(path.clone()), anyhow::anyhow!("{err}")))?;
            let parsed: RawConfiguration = toml::from_str(&raw)
                .map_err(|err| (Some(path.clone()), anyhow::anyhow!("{err}")))?;

            self.merge(parsed, &path)
                .map_err(|err| (Some(path.clone()), err))?;
        }

        return Ok(());
    }

    /* Merge one file: a key that is set wins, a key that is absent never resets anything */
    fn merge(&mut self, parsed: RawConfiguration, path: &Path) -> anyhow::Result<()> {
        if let Some(main) = parsed.main
            && let Some(mode) = main.default_mode
        {
            if !is_mode_name(&mode) {
                return Err(anyhow::anyhow!(
                    "[main] default_mode {} is not one of: {}",
                    toml_string(&mode),
                    MODE_NAMES.join(", ")
                ));
            }
            self.default_mode = Some(Sourced {
                value: mode,
                source: path.to_path_buf(),
            });
        }

        if let Some(mass_storage) = parsed.mass_storage
            && let Some(storage_path) = mass_storage.storage_path
        {
            self.storage_path = Some(Sourced {
                value: storage_path,
                source: path.to_path_buf(),
            });
        }

        return Ok(());
    }

    pub fn is_broken(&self) -> bool {
        return matches!(self.state, ConfigState::Broken { .. });
    }

    /* Default mode to apply at startup; never set while the configuration is broken */
    pub fn default_mode(&self) -> Option<&str> {
        return self.default_mode.as_ref().map(|mode| mode.value.as_str());
    }

    /* Backing image for mass_storage_mode / cdrom_mode, from [mass_storage]. */
    pub fn storage_path(&self) -> anyhow::Result<String> {
        match &self.storage_path {
            Some(path) => return Ok(path.value.clone()),
            None => {
                eprintln!("⚠️  storage_path not present in config");
                return Err(anyhow::anyhow!("storage_path not present in configuration"));
            }
        }
    }

    /* Human readable merged configuration, with the file that set each key */
    pub fn render(&self) -> String {
        let mut out = String::new();

        match &self.state {
            ConfigState::Ok => {
                let _ = writeln!(out, "# state: ok");
            }
            ConfigState::Broken { path, error } => {
                let path = path
                    .as_ref()
                    .map_or("(search)".to_string(), |p| p.display().to_string());
                let _ = writeln!(out, "# state: broken: {path}: {error}");
                let _ = writeln!(
                    out,
                    "# nothing from any file is used; gadgets usb-signaller does not own are preserved"
                );
            }
        }
        if self.files.is_empty() {
            let _ = writeln!(out, "# no configuration file found");
        }
        for file in &self.files {
            let _ = writeln!(out, "# read: {}", file.display());
        }

        let _ = writeln!(out, "[main]");
        match &self.default_mode {
            Some(mode) => {
                let _ = writeln!(
                    out,
                    "default_mode = {}    # {}",
                    toml_string(&mode.value),
                    mode.source.display()
                );
            }
            None => {
                let _ = writeln!(out, "# default_mode is not set");
            }
        }

        let _ = writeln!(out, "[mass_storage]");
        match &self.storage_path {
            Some(path) => {
                let _ = writeln!(
                    out,
                    "storage_path = {}    # {}",
                    toml_string(&path.value),
                    path.source.display()
                );
            }
            None => {
                let _ = writeln!(out, "# storage_path is not set");
            }
        }

        return out;
    }
}

/*
 * Test helper: a throwaway directory tree that acts as a filesystem root.
 * Only compiled for tests.
 */
#[cfg(test)]
pub mod testing {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    pub struct TempRoot {
        pub path: PathBuf,
    }

    impl TempRoot {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "usb-signaller-test-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst),
                name
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            return Self { path };
        }

        /* Write <root>/<relative>, creating parent directories */
        pub fn write(&self, relative: &str, contents: &str) -> PathBuf {
            let path = self.path.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            return path;
        }

        /* Create <root>/<relative> as a symlink to 'target' */
        pub fn symlink(&self, relative: &str, target: &Path) -> PathBuf {
            let path = self.path.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, &path).unwrap();
            return path;
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::TempRoot;
    use super::*;

    const USR_D: &str = "usr/lib/usb-signaller/usb-signaller.toml.d";
    const RUN_D: &str = "run/usb-signaller/usb-signaller.toml.d";
    const USR: &str = "usr/lib/usb-signaller/usb-signaller.toml";
    const ETC: &str = "etc/usb-signaller/usb-signaller.toml";
    const ETC_D: &str = "etc/usb-signaller/usb-signaller.toml.d";

    fn load(root: &TempRoot) -> Configuration {
        return Configuration::load_with_root(Some(&root.path));
    }

    #[test]
    fn missing_configuration_is_defaults() {
        let root = TempRoot::new("missing");
        let config = load(&root);
        assert_eq!(&config.state, &ConfigState::Ok);
        assert_eq!(config.default_mode(), None);
        assert!(config.storage_path().is_err());
        assert!(config.render().contains("no configuration file found"));
    }

    #[test]
    fn etc_main_file_masks_vendor_main_file() {
        let root = TempRoot::new("precedence");
        root.write(USR, "[main]\ndefault_mode = \"developer_mode\"\n");
        let etc = root.write(ETC, "[main]\ndefault_mode = \"charging_only\"\n");
        let config = load(&root);
        assert_eq!(config.default_mode(), Some("charging_only"));
        assert_eq!(config.default_mode.as_ref().unwrap().source, etc);
        assert_eq!(config.files, vec![etc]);
    }

    #[test]
    fn dropins_override_main_file_in_basename_order() {
        let root = TempRoot::new("dropins");
        root.write(ETC, "[main]\ndefault_mode = \"charging_only\"\n");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        let later = root.write(
            &format!("{ETC_D}/60-admin.toml"),
            "[main]\ndefault_mode = \"tethering_mode\"\n",
        );
        let config = load(&root);
        assert_eq!(config.default_mode(), Some("tethering_mode"));
        assert_eq!(config.default_mode.as_ref().unwrap().source, later);
    }

    #[test]
    fn same_basename_in_etc_replaces_vendor_dropin() {
        let root = TempRoot::new("same-basename");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        root.write(
            &format!("{ETC_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"mtp_ffs_mode\"\n",
        );
        let config = load(&root);
        assert_eq!(config.default_mode(), Some("mtp_ffs_mode"));
        assert_eq!(config.files.len(), 1);
    }

    #[test]
    fn dev_null_masks_a_dropin() {
        let root = TempRoot::new("mask");
        root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        root.symlink(&format!("{ETC_D}/50-smoo.toml"), Path::new("/dev/null"));
        let config = load(&root);
        assert_eq!(&config.state, &ConfigState::Ok);
        assert_eq!(config.default_mode(), None);
    }

    #[test]
    fn later_section_without_key_does_not_reset_it() {
        let root = TempRoot::new("merge");
        let vendor = root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n[mass_storage]\nstorage_path = \"/srv/a.iso\"\n",
        );
        root.write(
            &format!("{ETC_D}/60-admin.toml"),
            "[main]\n[mass_storage]\n",
        );
        let config = load(&root);
        assert_eq!(config.default_mode(), Some("developer_mode"));
        assert_eq!(config.default_mode.as_ref().unwrap().source, vendor);
        assert_eq!(config.storage_path().unwrap(), "/srv/a.iso");
    }

    #[test]
    fn run_dropin_is_found_without_var_run() {
        let root = TempRoot::new("run");
        let run = root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        assert!(!root.path.join("var/run").exists());
        let config = load(&root);
        assert_eq!(config.default_mode(), Some("developer_mode"));
        assert_eq!(config.files, vec![run]);
    }

    #[test]
    fn unknown_sections_and_main_keys_are_ignored() {
        let root = TempRoot::new("unknown");
        root.write(
            ETC,
            "[main]\ndefault_mode = \"developer_mode\"\nfuture_key = 1\n[future]\nx = 2\n",
        );
        let config = load(&root);
        assert_eq!(&config.state, &ConfigState::Ok);
        assert_eq!(config.default_mode(), Some("developer_mode"));
    }

    #[test]
    fn parse_error_is_broken_and_drops_every_value() {
        let root = TempRoot::new("parse-error");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        let broken = root.write(&format!("{RUN_D}/60-broken.toml"), "[main\n");
        let config = load(&root);
        match &config.state {
            ConfigState::Broken { path, .. } => assert_eq!(path.as_ref(), Some(&broken)),
            ConfigState::Ok => panic!("expected a broken configuration"),
        }
        assert!(config.is_broken());
        assert_eq!(config.default_mode(), None);
        assert!(config.render().contains("# state: broken"));
    }

    #[test]
    fn invalid_default_mode_is_broken() {
        let root = TempRoot::new("invalid-mode");
        root.write(ETC, "[main]\ndefault_mode = \"mtp_mode\"\n");
        let config = load(&root);
        assert!(config.is_broken());
        assert_eq!(config.default_mode(), None);
    }

    #[test]
    fn wrong_type_is_broken() {
        let root = TempRoot::new("wrong-type");
        root.write(ETC, "[main]\ndefault_mode = 3\n");
        assert!(load(&root).is_broken());
    }

    #[test]
    fn unreadable_dropin_directory_is_broken() {
        let root = TempRoot::new("enotdir");
        /* A regular file where the drop-in directory should be gives ENOTDIR */
        root.write(RUN_D, "not a directory");
        let config = load(&root);
        assert!(config.is_broken());
    }

    #[test]
    fn render_names_the_source_of_each_key() {
        let root = TempRoot::new("render");
        let vendor = root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\ndefault_mode = \"developer_mode\"\n",
        );
        let rendered = load(&root).render();
        assert!(rendered.contains("# state: ok"));
        assert!(rendered.contains(&format!(
            "default_mode = \"developer_mode\"    # {}",
            vendor.display()
        )));
        assert!(rendered.contains("# storage_path is not set"));
    }
}
