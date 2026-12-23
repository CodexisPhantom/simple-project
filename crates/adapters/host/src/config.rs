//! Host configuration: dump directory, the `SIXM_DUMP=0` switch and the build data of a developer.
//!
//! `HostConfig` is resolved once on the worker before crash handling is armed. The dump
//! directory defaults to [`sixm_telemetry::paths::dump_dir`] for the client role; `SIXM_DUMP=0`
//! disables minidumps for a bisect while the crash record is still written
//! (observability.md §3.4, P3).

use std::path::{Path, PathBuf};

use sixm_telemetry::paths::{self, Role};

use crate::crash::CrashPolicy;

/// Environment switch that disables minidumps when set to `0`/`false`/`no`/`off`.
pub const DUMP_ENV: &str = "SIXM_DUMP";

/// Folder with build data files of a developer. Whoever sets it wants them before the embedded ones.
pub const BUILD_DATA_ENV: &str = "SIXM_BUILD_DATA";

/// Host configuration resolved from the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostConfig {
    /// Directory receiving the crash record and the `.dmp` file.
    pub dump_dir: PathBuf,
    /// Whether minidumps are enabled; `SIXM_DUMP=0` turns this off.
    pub dump_enabled: bool,
    /// Where a developer keeps build data, `None` for players.
    pub build_data_dir: Option<PathBuf>,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            dump_dir: paths::dump_dir(Role::Client),
            dump_enabled: true,
            build_data_dir: None,
        }
    }
}

impl HostConfig {
    /// Resolve the host config from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Resolve from a lookup function (the test seam for environment values).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut config = Self::default();
        if let Some(value) = get(DUMP_ENV) {
            config.dump_enabled = !is_disabled(&value);
        }
        config.build_data_dir = get(BUILD_DATA_ENV).map(PathBuf::from);
        config
    }

    /// The crash policy for this host config.
    pub fn crash_policy(&self) -> CrashPolicy {
        CrashPolicy {
            dump_dir: self.dump_dir.clone(),
            dump_enabled: self.dump_enabled,
            ..CrashPolicy::default()
        }
    }
}

/// What the player is called on a server without accounts: `[client] name` in the config file.
pub fn player_name(config_file: &Path) -> String {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Client {
        name: String,
    }
    let client: Client = sixm_common::config::load_section(config_file, "client")
        .inspect_err(|error| tracing::debug!(%error, "no name in the config file"))
        .unwrap_or_default();
    match client.name.trim() {
        "" => "Player".to_owned(),
        name => name.to_owned(),
    }
}

fn is_disabled(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

#[cfg(test)]
mod tests {
    use super::{BUILD_DATA_ENV, DUMP_ENV, HostConfig, player_name};
    use sixm_telemetry::paths::{self, Role};
    use std::path::PathBuf;

    #[test]
    fn the_name_of_the_player_comes_from_the_config_file() {
        let name = format!("sixm-host-config-{}.toml", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert_eq!(player_name(&file), "Player");
        for (text, name) in [
            ("[client]\nname = \" Ann \"", "Ann"),
            ("[client]\nname = \"\"", "Player"),
            ("[log]\nconsole = true", "Player"),
        ] {
            std::fs::write(&file, text).expect("config");
            assert_eq!(player_name(&file), name, "{text}");
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn sixm_dump_zero_turns_the_dump_off() {
        let config = HostConfig::from_lookup(|name| (name == DUMP_ENV).then(|| "0".to_owned()));
        assert!(!config.dump_enabled);
        assert!(!config.crash_policy().dump_enabled);
        assert_eq!(config.dump_dir, paths::dump_dir(Role::Client));
    }

    #[test]
    fn sixm_dump_other_values_keep_the_dump_on() {
        for value in [None, Some("1"), Some("true"), Some("yes")] {
            let config = HostConfig::from_lookup(|name| {
                if name == DUMP_ENV {
                    value.map(str::to_owned)
                } else {
                    None
                }
            });
            assert!(config.dump_enabled, "{value:?}");
        }
    }

    #[test]
    fn build_data_of_a_developer_is_asked_for_by_name() {
        assert_eq!(HostConfig::from_lookup(|_| None).build_data_dir, None);
        let get = |name: &str| (name == BUILD_DATA_ENV).then(|| r"C:\builds".to_owned());
        let dir = HostConfig::from_lookup(get).build_data_dir;
        assert_eq!(dir, Some(PathBuf::from(r"C:\builds")));
    }

    #[test]
    fn dump_directory_flows_into_the_crash_policy() {
        let config = HostConfig {
            dump_dir: PathBuf::from(r"C:\SixM\dumps"),
            ..HostConfig::default()
        };
        assert_eq!(config.crash_policy().dump_dir, config.dump_dir);
    }
}
