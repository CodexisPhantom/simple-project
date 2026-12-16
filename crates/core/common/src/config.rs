//! TOML config loading with environment overrides.
//!
//! Precedence is environment, then file, then the documented defaults:
//! values in the file replace [`LogSettings::default`] and `SIXM_*`
//! environment variables replace both. Unknown sections and keys (the
//! launcher's `[ui]`, `[launcher]` and `[layer]`, the later `[metrics]` and
//! `[record]`) are ignored so one shared `config.toml` survives every
//! process's load.

use std::path::{Path, PathBuf};

use sixm_telemetry::Role;

use crate::logging::LogSettings;
use crate::{Error, Result};

/// Config file schema version this build understands.
pub const SCHEMA_VERSION: u32 = 1;

/// Compatibility alias for the crate's single public error type.
pub type ConfigError = Error;

/// The process configuration: schema version and logging settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Schema version read from the file, or [`SCHEMA_VERSION`] when absent.
    pub schema: u32,
    /// Logging settings from `[log]`.
    pub log: LogSettings,
    /// Interval between metrics snapshots, in milliseconds (observability.md §5.4).
    pub metrics_interval_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            log: LogSettings::default(),
            metrics_interval_ms: 5000,
        }
    }
}

/// The role default config path: `<data_dir(role)>/config.toml`.
pub fn default_path(role: Role) -> PathBuf {
    sixm_telemetry::paths::data_dir(role).join("config.toml")
}

/// Loads one typed table (for example `[ui]`) from the shared config file at
/// `path`.
///
/// Reading and TOML error locations match [`Config::load`]. Unknown sections
/// and keys are ignored by the caller's serde type; an absent table yields
/// `T::default()` and a missing file is [`Error::ConfigNotFound`].
pub fn load_section<T>(path: impl AsRef<Path>, section: &str) -> Result<T>
where
    T: serde::de::DeserializeOwned + Default,
{
    let path = path.as_ref();
    let text = read_file(path)?;
    let mut table: toml::Table = toml::from_str(&text).map_err(|source| {
        let (line, column) = source
            .span()
            .map(|span| line_and_column(&text, span.start))
            .unwrap_or((1, 1));
        Error::ConfigParse {
            path: path.to_path_buf(),
            line,
            column,
            source: Box::new(source),
        }
    })?;
    let Some(value) = table.remove(section) else {
        return Ok(T::default());
    };
    value.try_into().map_err(|source| Error::ConfigSection {
        path: path.to_path_buf(),
        section: section.to_owned(),
        source: Box::new(source),
    })
}

fn read_file(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            Error::ConfigNotFound {
                path: path.to_path_buf(),
            }
        } else {
            Error::ConfigRead {
                path: path.to_path_buf(),
                source,
            }
        }
    })
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct FileConfig {
    schema: Option<u32>,
    log: Option<FileLogSettings>,
}

/// Raw `[log]` fields before defaults are filled in. Fields stay optional so
/// the documented defaults live only in [`LogSettings::default`].
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct FileLogSettings {
    filter: Option<String>,
    dir: Option<PathBuf>,
    file: Option<bool>,
    console: Option<bool>,
    max_file_mb: Option<u32>,
    max_dir_mb: Option<u32>,
    retention_days: Option<u32>,
    queue_lines: Option<usize>,
}

impl FileLogSettings {
    fn into_log_settings(self) -> LogSettings {
        let defaults = LogSettings::default();
        LogSettings {
            filter: self.filter.filter(|value| !value.is_empty()),
            dir: self.dir.filter(|path| !path.as_os_str().is_empty()),
            file: self.file.unwrap_or(defaults.file),
            console: self.console.unwrap_or(defaults.console),
            max_file_mb: self.max_file_mb.unwrap_or(defaults.max_file_mb),
            max_dir_mb: self.max_dir_mb.unwrap_or(defaults.max_dir_mb),
            retention_days: self.retention_days.unwrap_or(defaults.retention_days),
            queue_lines: self.queue_lines.unwrap_or(defaults.queue_lines),
        }
    }
}

impl Config {
    /// The role default config path: `<data_dir(role)>/config.toml`.
    pub fn default_path(role: Role) -> PathBuf {
        default_path(role)
    }

    /// Load config from `path`, then apply `SIXM_*` overrides from the real
    /// environment.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = read_file(path)?;
        let config = Self::from_toml_str(&text, path)?;
        Ok(config.with_env_overrides())
    }

    /// Apply `SIXM_LOG`, `SIXM_LOG_DIR`, `SIXM_LOG_CONSOLE` and
    /// `SIXM_METRICS_INTERVAL_MS` overrides from the real environment.
    pub fn with_env_overrides(mut self) -> Self {
        self.apply_env_overrides_from(|name| std::env::var(name).ok());
        self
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
            && let Some(console) = parse_bool(&value)
        {
            self.log.console = console;
        }
        if let Some(value) = get("SIXM_METRICS_INTERVAL_MS")
            && let Ok(interval_ms) = value.parse::<u64>()
        {
            self.metrics_interval_ms = interval_ms;
        }
    }

    fn from_toml_str(text: &str, path: &Path) -> Result<Self> {
        let file: FileConfig = toml::from_str(text).map_err(|source| {
            let (line, column) = source
                .span()
                .map(|span| line_and_column(text, span.start))
                .unwrap_or((1, 1));
            Error::ConfigParse {
                path: path.to_path_buf(),
                line,
                column,
                source: Box::new(source),
            }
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
        if let Some(log) = file.log {
            config.log = log.into_log_settings();
        }
        Ok(config)
    }
}

fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let prefix = &text[..offset.min(text.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix
        .rsplit_once('\n')
        .map_or(prefix.len() + 1, |(_, tail)| tail.len() + 1);
    (line, column)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, SCHEMA_VERSION};
    use crate::logging::LogSettings;
    use sixm_telemetry::Role;
    use std::path::{Path, PathBuf};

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

        let config = Config::default();
        assert_eq!(config.log, log);
        assert_eq!(config.schema, SCHEMA_VERSION);
        assert_eq!(config.metrics_interval_ms, 5000);
        assert_eq!(SCHEMA_VERSION, 1);
    }

    #[test]
    fn env_beats_file_beats_default() {
        let path = Path::new("test.toml");
        let text =
            "schema = 1\n[log]\nfilter = \"file-filter\"\ndir = \"file-dir\"\nconsole = true\n";

        // Neither file nor environment: documented defaults.
        let config = Config::from_toml_str("", path).unwrap();
        assert_eq!(config.log, LogSettings::default());

        // File beats the default for each field it sets.
        let config = Config::from_toml_str(text, path).unwrap();
        assert_eq!(config.log.filter.as_deref(), Some("file-filter"));
        assert_eq!(config.log.dir, Some(PathBuf::from("file-dir")));
        assert!(config.log.console);
        assert_eq!(config.log.max_file_mb, 64);

        // SIXM_LOG_DIR and SIXM_LOG_CONSOLE beat the file.
        let mut config = Config::from_toml_str(text, path).unwrap();
        config.apply_env_overrides_from(|name| match name {
            "SIXM_LOG_DIR" => Some("env-dir".to_string()),
            "SIXM_LOG_CONSOLE" => Some("0".to_string()),
            _ => None,
        });
        assert_eq!(config.log.dir, Some(PathBuf::from("env-dir")));
        assert!(!config.log.console);

        // SIXM_LOG also overrides the file filter; console accepts true spellings.
        let mut config = Config::from_toml_str(text, path).unwrap();
        config.apply_env_overrides_from(|name| match name {
            "SIXM_LOG" => Some("debug".to_string()),
            "SIXM_LOG_CONSOLE" => Some("1".to_string()),
            _ => None,
        });
        assert_eq!(config.log.filter.as_deref(), Some("debug"));
        assert!(config.log.console);

        let mut config = Config::from_toml_str(text, path).unwrap();
        config.apply_env_overrides_from(|name| match name {
            "SIXM_METRICS_INTERVAL_MS" => Some("10000".to_string()),
            _ => None,
        });
        assert_eq!(config.metrics_interval_ms, 10000);
    }

    #[test]
    fn unknown_sections_do_not_fail() {
        let text = r#"
schema = 1

[log]
filter = "info"
dir = ""
console = false
max_file_mb = 32

[ui]
theme = "dark"

[launcher]
channel = "stable"

[layer]
id = "larp"
"#;
        let config = Config::from_toml_str(text, Path::new("shared.toml")).unwrap();
        assert_eq!(config.schema, 1);
        assert_eq!(config.log.filter.as_deref(), Some("info"));
        assert_eq!(config.log.dir, None);
        assert!(!config.log.console);
        assert_eq!(config.log.max_file_mb, 32);
        assert!(config.log.file);
        assert_eq!(config.log.max_dir_mb, 200);
        assert_eq!(config.log.retention_days, 7);
        assert_eq!(config.log.queue_lines, 4096);
    }

    #[test]
    fn default_path_is_the_role_data_dir() {
        for role in [
            Role::Client,
            Role::Server,
            Role::Bot,
            Role::Launcher,
            Role::Services,
        ] {
            let expected = sixm_telemetry::paths::data_dir(role).join("config.toml");
            assert_eq!(Config::default_path(role), expected);
            assert_eq!(super::default_path(role), expected);
        }
    }

    #[test]
    fn load_reads_file_and_missing_is_not_found() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!("sixm-config-test-{}-load.toml", std::process::id()));
        std::fs::write(&file, "[log]\nmax_file_mb = 33\n").unwrap();
        let config = Config::load(&file).unwrap();
        assert_eq!(config.log.max_file_mb, 33);
        assert_eq!(config.log.retention_days, 7);
        std::fs::remove_file(&file).ok();

        let missing = dir.join(format!(
            "sixm-config-test-{}-missing.toml",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        match Config::load(&missing) {
            Err(super::Error::ConfigNotFound { path }) => assert_eq!(path, missing),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn parse_error_names_path_line_and_column() {
        let error =
            Config::from_toml_str("[log\nconsole = true\n", Path::new("broken.toml")).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("broken.toml"), "{message}");
        assert!(message.contains("line 1"), "{message}");
        assert!(message.contains("column 5"), "{message}");
    }

    #[test]
    fn unknown_schema_warns_and_continues() {
        let config = Config::from_toml_str("schema = 99\n", Path::new("test.toml")).unwrap();
        assert_eq!(config.schema, 99);
    }

    #[derive(Debug, Default, PartialEq, serde::Deserialize)]
    #[serde(default)]
    struct TestUiSection {
        max_fps: u32,
        dev_tools: bool,
    }

    #[test]
    fn load_section_reads_table_and_defaults_absent_section() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!(
            "sixm-config-section-test-{}-read.toml",
            std::process::id()
        ));
        std::fs::write(
            &file,
            "schema = 1\n[ui]\nmax_fps = 30\ndev_tools = true\n[log]\nconsole = false\n",
        )
        .unwrap();
        let section: TestUiSection = super::load_section(&file, "ui").unwrap();
        assert_eq!(
            section,
            TestUiSection {
                max_fps: 30,
                dev_tools: true,
            }
        );
        let absent: TestUiSection = super::load_section(&file, "launcher").unwrap();
        assert_eq!(absent, TestUiSection::default());
        std::fs::remove_file(&file).ok();
    }

    #[test]
    fn load_section_reports_missing_file_and_invalid_section() {
        let dir = std::env::temp_dir();
        let missing = dir.join(format!(
            "sixm-config-section-test-{}-missing.toml",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        match super::load_section::<TestUiSection>(&missing, "ui") {
            Err(crate::Error::ConfigNotFound { path }) => assert_eq!(path, missing),
            other => panic!("expected ConfigNotFound, got {other:?}"),
        }

        let invalid = dir.join(format!(
            "sixm-config-section-test-{}-invalid.toml",
            std::process::id()
        ));
        std::fs::write(&invalid, "[ui]\nmax_fps = \"fast\"\n").unwrap();
        match super::load_section::<TestUiSection>(&invalid, "ui") {
            Err(crate::Error::ConfigSection { section, .. }) => assert_eq!(section, "ui"),
            other => panic!("expected ConfigSection, got {other:?}"),
        }
        std::fs::remove_file(&invalid).ok();
    }
}
