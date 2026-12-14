//! TOML config loading with environment overrides.
//!
//! Precedence is env, then file, then [`Config::default`]: values present
//! in the file replace the documented defaults, and `SIXM_*` variables
//! replace both. Unknown sections and keys are ignored.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::logging::LogSettings;

/// Config file schema this binary understands.
pub const SCHEMA_VERSION: u32 = 1;

/// Errors from [`Config::load`].
#[derive(Debug)]
pub enum ConfigError {
    /// The file does not exist.
    NotFound {
        /// The path passed to [`Config::load`].
        path: PathBuf,
    },
    /// The file exists but could not be read.
    Read {
        /// The path passed to [`Config::load`].
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The file was read but is not valid TOML/config.
    Parse {
        /// The path the text was read from.
        path: PathBuf,
        /// The underlying TOML error (its `Display` carries line+column).
        source: toml::de::Error,
    },
}

/// The result type used by fallible config operations.
pub type Result<T> = std::result::Result<T, ConfigError>;

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { path } => {
                write!(f, "config file not found: {}", path.display())
            }
            Self::Read { path, source } => {
                write!(f, "failed to read config {}: {source}", path.display())
            }
            Self::Parse { path, source } => {
                write!(f, "invalid config {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound { .. } => None,
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
        }
    }
}

/// The process configuration: schema plus logging settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Schema version read from the file, or [`SCHEMA_VERSION`].
    pub schema: u32,
    /// Logging settings from `[log]`.
    pub log: LogSettings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            log: LogSettings::default(),
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct FileConfig {
    schema: Option<u32>,
    log: Option<LogSettings>,
}

/// The role default config path: `<data_dir(role)>/config.toml`.
pub fn default_path(role: sixm_telemetry::Role) -> PathBuf {
    Config::default_path(role)
}

impl Config {
    /// Load config from `path`, then apply `SIXM_*` overrides from the
    /// real environment.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                ConfigError::NotFound {
                    path: path.to_path_buf(),
                }
            } else {
                ConfigError::Read {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })?;
        let config = Self::from_toml_str(&text, path)?;
        Ok(config.with_env_overrides())
    }

    /// Apply `SIXM_*` overrides from the real environment.
    pub fn with_env_overrides(mut self) -> Self {
        self.apply_env_overrides_from(|name| std::env::var(name).ok());
        self
    }

    /// The role default config path: `<data_dir(role)>/config.toml`.
    pub fn default_path(role: sixm_telemetry::Role) -> PathBuf {
        sixm_telemetry::paths::data_dir(role).join("config.toml")
    }

    fn apply_env_overrides_from(&mut self, get: impl Fn(&str) -> Option<String>) {
        if let Some(value) = get("SIXM_LOG")
            && !value.is_empty()
        {
            self.log.filter = Some(value);
        }
        if let Some(value) = get("SIXM_LOG_DIR")
            && !value.is_empty()
        {
            self.log.dir = Some(PathBuf::from(value));
        }
        if let Some(value) = get("SIXM_LOG_CONSOLE")
            && !value.trim().is_empty()
        {
            match value.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => self.log.console = true,
                "0" | "false" | "no" | "off" => self.log.console = false,
                _ => {}
            }
        }
    }

    fn from_toml_str(text: &str, path: &Path) -> Result<Self> {
        let file: FileConfig = toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        let mut config = Self::default();
        if let Some(schema) = file.schema {
            config.schema = schema;
            if schema != SCHEMA_VERSION {
                eprintln!(
                    "warning: config {} has schema={schema}, expected {SCHEMA_VERSION}; continuing",
                    path.display()
                );
            }
        }
        if let Some(mut log) = file.log {
            if log
                .dir
                .as_ref()
                .is_some_and(|dir| dir.as_os_str().is_empty())
            {
                log.dir = None;
            }
            if log.filter.as_deref() == Some("") {
                log.filter = None;
            }
            config.log = log;
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, SCHEMA_VERSION};
    use crate::logging::LogSettings;
    use sixm_telemetry::Role;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn defaults_match_the_documented_numbers() {
        let log = LogSettings::default();
        assert_eq!(log.queue_lines, 4096);
        assert_eq!(log.max_file_mb, 64);
        assert_eq!(log.max_dir_mb, 200);
        assert_eq!(log.retention_days, 7);
        assert!(log.file);
        assert!(log.console);
        assert_eq!(log.filter, None);
        assert_eq!(log.dir, None);
        assert_eq!(Config::default().log, log);
        assert_eq!(Config::default().schema, 1);
        assert_eq!(SCHEMA_VERSION, 1);
    }

    fn fake_env(map: HashMap<&str, &str>) -> impl Fn(&str) -> Option<String> {
        move |name: &str| map.get(name).map(|value| (*value).to_string())
    }

    #[test]
    fn env_beats_file_beats_default() {
        let text = "schema = 1\n[log]\ndir = \"file-dir\"\nconsole = true\n";
        // File beats default.
        let mut config = Config::from_toml_str(text, PathBuf::from("test.toml").as_path()).unwrap();
        config.apply_env_overrides_from(fake_env(HashMap::new()));
        assert_eq!(config.log.dir, Some(PathBuf::from("file-dir")));
        assert!(config.log.console);
        // Unset file fields keep documented defaults.
        assert_eq!(config.log.max_file_mb, 64);
        // Env beats file.
        let mut env = HashMap::new();
        env.insert("SIXM_LOG_DIR", "env-dir");
        env.insert("SIXM_LOG_CONSOLE", "0");
        let mut config = Config::from_toml_str(text, PathBuf::from("test.toml").as_path()).unwrap();
        config.apply_env_overrides_from(fake_env(env));
        assert_eq!(config.log.dir, Some(PathBuf::from("env-dir")));
        assert!(!config.log.console);
        // Neither: documented defaults.
        let mut config = Config::from_toml_str("", PathBuf::from("test.toml").as_path()).unwrap();
        config.apply_env_overrides_from(fake_env(HashMap::new()));
        assert_eq!(config.log, LogSettings::default());
    }

    #[test]
    fn unknown_sections_do_not_fail() {
        let text = "schema = 1\n[log]\nconsole = false\nmax_file_mb = 32\n\
            [ui]\ntheme = \"dark\"\n[launcher]\nauto_update = true\n\
            [layer]\nfoo = 1\n";
        let config = Config::from_toml_str(text, PathBuf::from("test.toml").as_path()).unwrap();
        assert!(!config.log.console);
        assert_eq!(config.log.max_file_mb, 32);
        assert!(config.log.file);
        assert_eq!(config.log.max_dir_mb, 200);
        assert_eq!(config.log.retention_days, 7);
        assert_eq!(config.log.queue_lines, 4096);
    }

    #[test]
    fn default_path_is_the_role_data_dir() {
        assert_eq!(
            Config::default_path(Role::Server),
            sixm_telemetry::paths::data_dir(Role::Server).join("config.toml")
        );
        assert_eq!(
            Config::default_path(Role::Client),
            sixm_telemetry::paths::data_dir(Role::Client).join("config.toml")
        );
        assert_eq!(
            super::default_path(Role::Server),
            Config::default_path(Role::Server)
        );
    }

    #[test]
    fn load_reads_file_and_missing_is_not_found() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!("sixm-config-test-{}-load.toml", std::process::id()));
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, "[log]\nconsole = false\nmax_file_mb = 33\n").unwrap();
        let config = Config::load(&file).unwrap();
        assert!(!config.log.console);
        assert_eq!(config.log.max_file_mb, 33);
        std::fs::remove_file(&file).ok();
        let missing = dir.join(format!(
            "sixm-config-test-{}-missing.toml",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        match Config::load(&missing) {
            Err(super::ConfigError::NotFound { path }) => assert_eq!(path, missing),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn unknown_schema_warns_and_continues() {
        let config =
            Config::from_toml_str("schema = 99\n", PathBuf::from("test.toml").as_path()).unwrap();
        assert_eq!(config.schema, 99);
    }
}
