use serde::Deserialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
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

/* Gadget directories starting with this prefix are created and owned by usb-signaller */
pub const OWNED_GADGET_PREFIX: &str = "usb-signaller-";

/* One configuration file as written on disk, every key optional */
#[derive(Debug, Deserialize, Default)]
struct RawConfiguration {
    main: Option<RawMainConfiguration>,
    mass_storage: Option<RawMassStorageConfiguration>,
    gadget: Option<BTreeMap<String, RawGadgetConfiguration>>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMainConfiguration {
    default_mode: Option<String>,
    foreign_gadgets: Option<String>,
    /*
     * Unknown keys stay allowed, for forward compatibility, but are
     * reported: a typo such as foreign_gadget would otherwise silently
     * fall back to the default.
     */
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
}

/*
 * [gadget.<dir>]: a configfs gadget created by someone else, for example an
 * initramfs. Unknown keys are an error: a typo must never silently drop a
 * pinned function.
 */
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawGadgetConfiguration {
    adopt: Option<bool>,
    pinned_functions: Option<Vec<String>>,
    config: Option<String>,
    keep_identity: Option<bool>,
    allowed_modes: Option<Vec<String>>,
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

/* What to do with a bound gadget that usb-signaller neither owns nor has declared */
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ForeignGadgets {
    /* Disable and remove it when switching modes (the historical behaviour) */
    #[default]
    Replace,
    /* Never touch it: refuse mode switches while it holds the UDC */
    Preserve,
}

impl ForeignGadgets {
    pub fn as_str(&self) -> &'static str {
        return match self {
            ForeignGadgets::Replace => "replace",
            ForeignGadgets::Preserve => "preserve",
        };
    }
}

/*
 * A gadget declared in a [gadget.<dir>] table. usb-signaller never disables,
 * removes or replaces a declared gadget.
 */
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GadgetDeclaration {
    /* Manage the gadget in place while it stays bound (default: false) */
    pub adopt: Option<Sourced<bool>>,
    /* Union across files: function -> first file that pinned it */
    pub pinned_functions: BTreeMap<String, PathBuf>,
    /* Configuration directory to manage when the gadget has several */
    pub config: Option<Sourced<String>>,
    /* Keep the gadget's vendor/product IDs, class and strings (default: true) */
    pub keep_identity: Option<Sourced<bool>>,
    /* Intersection across the files that set it, and those files */
    pub allowed_modes: Option<(BTreeSet<String>, Vec<PathBuf>)>,
}

impl GadgetDeclaration {
    pub fn pins(&self) -> BTreeSet<String> {
        return self.pinned_functions.keys().cloned().collect();
    }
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
    foreign_gadgets: Option<Sourced<ForeignGadgets>>,
    storage_path: Option<Sourced<String>>,
    gadgets: BTreeMap<String, GadgetDeclaration>,
    /* Unknown [main] keys, ignored, and the file that set each */
    ignored: Vec<Sourced<String>>,
}

pub fn is_mode_name(mode: &str) -> bool {
    return MODE_NAMES.contains(&mode);
}

pub fn is_owned_gadget(gadget: &str) -> bool {
    return gadget.starts_with(OWNED_GADGET_PREFIX);
}

/* A single configfs directory name: no path separator, NUL or whitespace */
fn is_plain_name(name: &str) -> bool {
    return !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\0')
        && !name.chars().any(char::is_whitespace);
}

/* A function instance as named in configfs: <driver>.<instance> */
pub fn is_function_name(name: &str) -> bool {
    return is_plain_name(name)
        && name
            .split_once('.')
            .is_some_and(|(driver, instance)| !driver.is_empty() && !instance.is_empty());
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

/* A table key, bare when TOML allows it */
fn toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return key.to_string();
    }
    return toml_string(key);
}

fn toml_list<'a>(values: impl IntoIterator<Item = &'a String>) -> String {
    let values: Vec<String> = values.into_iter().map(|v| toml_string(v)).collect();
    return format!("[{}]", values.join(", "));
}

fn display_paths<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> String {
    let mut unique: Vec<String> = vec![];
    for path in paths {
        let path = path.display().to_string();
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    return unique.join(", ");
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
        let (default_mode, foreign_gadgets) = match parsed.main {
            Some(main) => {
                for key in main.unknown.keys() {
                    eprintln!(
                        "⚠️  Unknown key {} under [main] in {}: ignored",
                        toml_key(key),
                        path.display()
                    );
                    self.ignored.push(Sourced {
                        value: key.clone(),
                        source: path.to_path_buf(),
                    });
                }
                (main.default_mode, main.foreign_gadgets)
            }
            None => (None, None),
        };

        if let Some(mode) = default_mode {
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

        if let Some(foreign) = foreign_gadgets {
            let policy = match foreign.as_str() {
                "replace" => ForeignGadgets::Replace,
                "preserve" => ForeignGadgets::Preserve,
                _ => {
                    return Err(anyhow::anyhow!(
                        "[main] foreign_gadgets {} is not \"replace\" or \"preserve\"",
                        toml_string(&foreign)
                    ));
                }
            };
            self.foreign_gadgets = Some(Sourced {
                value: policy,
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

        for (name, raw) in parsed.gadget.unwrap_or_default() {
            self.merge_gadget(&name, raw, path)
                .map_err(|err| anyhow::anyhow!("[gadget.{}]: {err}", toml_key(&name)))?;
        }

        return Ok(());
    }

    fn merge_gadget(
        &mut self,
        name: &str,
        raw: RawGadgetConfiguration,
        path: &Path,
    ) -> anyhow::Result<()> {
        if !is_plain_name(name) {
            return Err(anyhow::anyhow!(
                "not a gadget directory name (empty, or contains '/', NUL or whitespace)"
            ));
        }
        if is_owned_gadget(name) {
            return Err(anyhow::anyhow!(
                "gadget names starting with {OWNED_GADGET_PREFIX} belong to usb-signaller and cannot be declared"
            ));
        }

        /* Validate the whole table before merging anything from it */
        for function in raw.pinned_functions.iter().flatten() {
            if !is_function_name(function) {
                return Err(anyhow::anyhow!(
                    "pinned function {} is not <driver>.<instance> without '/', NUL or whitespace",
                    toml_string(function)
                ));
            }
        }
        if let Some(config) = &raw.config
            && !is_plain_name(config)
        {
            return Err(anyhow::anyhow!(
                "config {} is not a configuration directory name",
                toml_string(config)
            ));
        }
        for mode in raw.allowed_modes.iter().flatten() {
            if !is_mode_name(mode) {
                return Err(anyhow::anyhow!(
                    "allowed mode {} is not one of: {}",
                    toml_string(mode),
                    MODE_NAMES.join(", ")
                ));
            }
        }

        let declaration = self.gadgets.entry(name.to_string()).or_default();
        let sourced = |value| Sourced {
            value,
            source: path.to_path_buf(),
        };

        if let Some(adopt) = raw.adopt {
            declaration.adopt = Some(sourced(adopt));
        }
        if let Some(keep_identity) = raw.keep_identity {
            declaration.keep_identity = Some(sourced(keep_identity));
        }
        if let Some(config) = raw.config {
            declaration.config = Some(Sourced {
                value: config,
                source: path.to_path_buf(),
            });
        }

        /* Pins are a union: a later file can add pins but never remove one */
        for function in raw.pinned_functions.unwrap_or_default() {
            declaration
                .pinned_functions
                .entry(function)
                .or_insert_with(|| path.to_path_buf());
        }

        /* Allowed modes are an intersection: every file that sets them can only narrow them */
        if let Some(modes) = raw.allowed_modes {
            let modes: BTreeSet<String> = modes.into_iter().collect();
            declaration.allowed_modes = Some(match declaration.allowed_modes.take() {
                Some((previous, mut sources)) => {
                    sources.push(path.to_path_buf());
                    (previous.intersection(&modes).cloned().collect(), sources)
                }
                None => (modes, vec![path.to_path_buf()]),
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

    /* Policy for bound gadgets that are neither owned nor declared; preserve when broken */
    pub fn foreign_gadgets(&self) -> ForeignGadgets {
        if self.is_broken() {
            return ForeignGadgets::Preserve;
        }
        return self
            .foreign_gadgets
            .as_ref()
            .map_or(ForeignGadgets::default(), |policy| policy.value);
    }

    /* Declaration for a gadget directory; nothing is declared while the configuration is broken */
    pub fn gadget(&self, name: &str) -> Option<&GadgetDeclaration> {
        return self.gadgets.get(name);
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

        match &self.foreign_gadgets {
            Some(policy) if !self.is_broken() => {
                let _ = writeln!(
                    out,
                    "foreign_gadgets = {}    # {}",
                    toml_string(policy.value.as_str()),
                    policy.source.display()
                );
            }
            _ => {
                let why = if self.is_broken() {
                    "broken configuration"
                } else {
                    "default"
                };
                let _ = writeln!(
                    out,
                    "foreign_gadgets = {}    # {why}",
                    toml_string(self.foreign_gadgets().as_str())
                );
            }
        }
        for key in &self.ignored {
            let _ = writeln!(
                out,
                "# unknown key {} ignored    # {}",
                toml_key(&key.value),
                key.source.display()
            );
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

        for (name, gadget) in &self.gadgets {
            let _ = writeln!(out, "[gadget.{}]", toml_key(name));
            match &gadget.adopt {
                Some(adopt) => {
                    let _ = writeln!(
                        out,
                        "adopt = {}    # {}",
                        adopt.value,
                        adopt.source.display()
                    );
                }
                None => {
                    let _ = writeln!(out, "adopt = false    # default");
                }
            }
            if !gadget.pinned_functions.is_empty() {
                let _ = writeln!(
                    out,
                    "pinned_functions = {}    # {}",
                    toml_list(gadget.pinned_functions.keys()),
                    display_paths(gadget.pinned_functions.values())
                );
            }
            if let Some(config) = &gadget.config {
                let _ = writeln!(
                    out,
                    "config = {}    # {}",
                    toml_string(&config.value),
                    config.source.display()
                );
            }
            match &gadget.keep_identity {
                Some(keep) => {
                    let _ = writeln!(
                        out,
                        "keep_identity = {}    # {}",
                        keep.value,
                        keep.source.display()
                    );
                }
                None => {
                    let _ = writeln!(out, "keep_identity = true    # default");
                }
            }
            if let Some((modes, sources)) = &gadget.allowed_modes {
                let _ = writeln!(
                    out,
                    "allowed_modes = {}    # intersection of {}",
                    toml_list(modes),
                    display_paths(sources)
                );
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
        assert!(
            config
                .render()
                .contains("# unknown key future_key ignored    # ")
        );
    }

    /* A typo in foreign_gadgets is reported, and the default stays */
    #[test]
    fn a_misspelt_main_key_is_reported() {
        let root = TempRoot::new("misspelt");
        root.write(ETC, "[main]\nforeign_gadget = \"preserve\"\n");
        let config = load(&root);
        assert_eq!(&config.state, &ConfigState::Ok);
        assert_eq!(config.foreign_gadgets(), ForeignGadgets::Replace);
        assert_eq!(config.ignored.len(), 1);
        assert_eq!(config.ignored[0].value, "foreign_gadget");
        assert!(
            config
                .render()
                .contains("# unknown key foreign_gadget ignored")
        );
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
    fn foreign_gadgets_defaults_to_replace() {
        let root = TempRoot::new("foreign-default");
        assert_eq!(load(&root).foreign_gadgets(), ForeignGadgets::Replace);
        root.write(ETC, "[main]\nforeign_gadgets = \"preserve\"\n");
        assert_eq!(load(&root).foreign_gadgets(), ForeignGadgets::Preserve);
    }

    #[test]
    fn invalid_foreign_gadgets_is_broken() {
        let root = TempRoot::new("foreign-invalid");
        root.write(ETC, "[main]\nforeign_gadgets = \"keep\"\n");
        let config = load(&root);
        assert!(config.is_broken());
        /* Broken fails closed */
        assert_eq!(config.foreign_gadgets(), ForeignGadgets::Preserve);
    }

    #[test]
    fn broken_configuration_preserves_and_declares_nothing() {
        let root = TempRoot::new("broken-preserve");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[main]\nforeign_gadgets = \"replace\"\n",
        );
        root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[gadget.smoo]\npinned_functions = [\"ffs.smoo\"]\n",
        );
        root.write(
            &format!("{ETC_D}/60-broken.toml"),
            "[main]\ndefault_mode = \n",
        );
        let config = load(&root);
        assert!(config.is_broken());
        assert_eq!(config.foreign_gadgets(), ForeignGadgets::Preserve);
        assert!(config.gadget("smoo").is_none());
        assert!(
            config
                .render()
                .contains("foreign_gadgets = \"preserve\"    # broken configuration")
        );
    }

    #[test]
    fn empty_gadget_table_declares_the_gadget() {
        let root = TempRoot::new("declare-empty");
        root.write(ETC, "[gadget.g1]\n");
        let config = load(&root);
        let gadget = config.gadget("g1").unwrap();
        assert!(gadget.pins().is_empty());
        assert_eq!(gadget.adopt, None);
        assert_eq!(gadget.keep_identity, None);
        assert!(config.gadget("g2").is_none());
    }

    #[test]
    fn pinned_functions_are_a_union() {
        let root = TempRoot::new("pin-union");
        let run = root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\"]\n",
        );
        let etc = root.write(
            &format!("{ETC_D}/60-admin.toml"),
            "[gadget.smoo]\npinned_functions = [\"acm.GS0\"]\n",
        );
        root.write(
            &format!("{ETC_D}/70-empty.toml"),
            "[gadget.smoo]\npinned_functions = []\n",
        );
        let config = load(&root);
        let gadget = config.gadget("smoo").unwrap();
        assert_eq!(
            gadget.pins().into_iter().collect::<Vec<String>>(),
            vec!["acm.GS0".to_string(), "ffs.smoo".to_string()]
        );
        assert_eq!(gadget.pinned_functions["ffs.smoo"], run);
        assert_eq!(gadget.pinned_functions["acm.GS0"], etc);
        /* adopt set in the first file survives later files that do not set it */
        assert!(gadget.adopt.as_ref().unwrap().value);
    }

    #[test]
    fn masking_the_dropin_removes_its_pins() {
        let root = TempRoot::new("pin-mask");
        root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[gadget.smoo]\npinned_functions = [\"ffs.smoo\"]\n",
        );
        root.symlink(&format!("{ETC_D}/50-smoo.toml"), Path::new("/dev/null"));
        assert!(load(&root).gadget("smoo").is_none());
    }

    #[test]
    fn allowed_modes_are_an_intersection() {
        let root = TempRoot::new("allowed-modes");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[gadget.smoo]\nallowed_modes = [\"charging_only\", \"developer_mode\", \"tethering_mode\"]\n",
        );
        root.write(
            &format!("{ETC_D}/60-admin.toml"),
            "[gadget.smoo]\nallowed_modes = [\"developer_mode\", \"mtp_ffs_mode\", \"charging_only\"]\n",
        );
        root.write(
            &format!("{ETC_D}/70-other.toml"),
            "[gadget.smoo]\nadopt = false\n",
        );
        let config = load(&root);
        let (modes, sources) = config
            .gadget("smoo")
            .unwrap()
            .allowed_modes
            .clone()
            .unwrap();
        assert_eq!(
            modes.into_iter().collect::<Vec<String>>(),
            vec!["charging_only".to_string(), "developer_mode".to_string()]
        );
        assert_eq!(sources.len(), 2);
    }

    #[test]
    fn scalar_gadget_keys_are_last_set_wins() {
        let root = TempRoot::new("gadget-scalars");
        root.write(
            &format!("{USR_D}/50-vendor.toml"),
            "[gadget.smoo]\nadopt = true\nkeep_identity = false\nconfig = \"c.1\"\n",
        );
        let etc = root.write(
            &format!("{ETC_D}/60-admin.toml"),
            "[gadget.smoo]\nadopt = false\n",
        );
        let config = load(&root);
        let gadget = config.gadget("smoo").unwrap();
        assert!(!gadget.adopt.as_ref().unwrap().value);
        assert_eq!(gadget.adopt.as_ref().unwrap().source, etc);
        assert!(!gadget.keep_identity.as_ref().unwrap().value);
        assert_eq!(gadget.config.as_ref().unwrap().value, "c.1");
    }

    #[test]
    fn unknown_gadget_key_is_broken() {
        let root = TempRoot::new("gadget-unknown");
        root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[gadget.smoo]\npinned_function = [\"ffs.smoo\"]\n",
        );
        let config = load(&root);
        assert!(config.is_broken());
        assert!(config.gadget("smoo").is_none());
    }

    #[test]
    fn invalid_gadget_values_are_broken() {
        for (name, contents) in [
            (
                "pin-no-dot",
                "[gadget.smoo]\npinned_functions = [\"ffs\"]\n",
            ),
            (
                "pin-empty-instance",
                "[gadget.smoo]\npinned_functions = [\"ffs.\"]\n",
            ),
            (
                "pin-slash",
                "[gadget.smoo]\npinned_functions = [\"ffs.a/b\"]\n",
            ),
            (
                "pin-space",
                "[gadget.smoo]\npinned_functions = [\"ffs.a b\"]\n",
            ),
            (
                "pin-nul",
                "[gadget.smoo]\npinned_functions = [\"ffs.a\\u0000\"]\n",
            ),
            (
                "pin-type",
                "[gadget.smoo]\npinned_functions = \"ffs.smoo\"\n",
            ),
            ("mode", "[gadget.smoo]\nallowed_modes = [\"mtp_mode\"]\n"),
            ("config", "[gadget.smoo]\nconfig = \"../c.1\"\n"),
            ("gadget-slash", "[gadget.\"a/b\"]\n"),
            ("gadget-owned", "[gadget.usb-signaller-developer]\n"),
            ("gadget-type", "gadget = 1\n"),
        ] {
            let root = TempRoot::new(name);
            root.write(ETC, contents);
            assert!(load(&root).is_broken(), "{name} should be broken");
        }
    }

    #[test]
    fn function_names() {
        assert!(is_function_name("ffs.smoo"));
        assert!(is_function_name("ncm.usb0"));
        assert!(is_function_name("mass_storage.0"));
        assert!(is_function_name("ffs.gadgetry-most-foul0-0"));
        assert!(!is_function_name("ffs"));
        assert!(!is_function_name(".smoo"));
        assert!(!is_function_name("ffs."));
        assert!(!is_function_name("ffs.a/b"));
        assert!(!is_function_name("ffs.a\tb"));
    }

    #[test]
    fn render_prints_gadget_tables() {
        let root = TempRoot::new("render-gadget");
        let run = root.write(
            &format!("{RUN_D}/50-smoo.toml"),
            "[gadget.smoo]\nadopt = true\npinned_functions = [\"ffs.smoo\"]\n",
        );
        root.write(&format!("{ETC_D}/50-quoted.toml"), "[gadget.\"g.1\"]\n");
        let rendered = load(&root).render();
        assert!(rendered.contains("[gadget.smoo]\n"));
        assert!(rendered.contains(&format!("adopt = true    # {}", run.display())));
        assert!(rendered.contains(&format!(
            "pinned_functions = [\"ffs.smoo\"]    # {}",
            run.display()
        )));
        assert!(rendered.contains("keep_identity = true    # default"));
        assert!(rendered.contains("[gadget.\"g.1\"]\n"));
        assert!(rendered.contains("foreign_gadgets = \"replace\"    # default"));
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
