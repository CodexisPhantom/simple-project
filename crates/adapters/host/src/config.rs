//! Host configuration: dump directory and the `SIXM_DUMP=0` switch.
//!
//! `HostConfig` is resolved once on the worker before crash handling is armed. The dump
//! directory defaults to [`sixm_telemetry::paths::dump_dir`] for the client role; `SIXM_DUMP=0`
//! disables minidumps for a bisect while the crash record is still written
//! (observability.md §3.4, P3).

use std::path::PathBuf;

use sixm_telemetry::paths::{self, Role};

use crate::crash::CrashPolicy;

/// Environment switch that disables minidumps when set to `0`/`false`/`no`/`off`.
pub const DUMP_ENV: &str = "SIXM_DUMP";

/// Host crash-related configuration resolved from the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostConfig {
    /// Directory receiving the crash record and the `.dmp` file.
    pub dump_dir: PathBuf,
    /// Whether minidumps are enabled; `SIXM_DUMP=0` turns this off.
    pub dump_enabled: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            dump_dir: paths::dump_dir(Role::Client),
            dump_enabled: true,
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

fn is_disabled(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

#[cfg(test)]
mod tests {
    use super::{DUMP_ENV, HostConfig};
    use sixm_telemetry::paths::{self, Role};
    use std::path::PathBuf;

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
    fn dump_directory_flows_into_the_crash_policy() {
        let config = HostConfig {
            dump_dir: PathBuf::from(r"C:\SixM\dumps"),
            ..HostConfig::default()
        };
        assert_eq!(config.crash_policy().dump_dir, config.dump_dir);
    }
}
