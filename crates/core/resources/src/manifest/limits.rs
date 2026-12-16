//! `[limits]` declarations and the §4 defaults.
//!
//! A manifest may lower its per-resource limits. A request above the server/client defaults needs an
//! operator grant in `server.cfg`; that policy check belongs to M6-010, which can inspect
//! [`Limits::above_defaults`]. This module only rejects values that cannot be limits at all.

use super::table::{optional_float, optional_u32, reject_unknown_keys};
use crate::error::{Error, Result};

/// Default server memory cap in MiB (scripting.md §4.3).
pub const DEFAULT_MEMORY_MB: u32 = 16;
/// Default CPU deadline in milliseconds per tick (scripting.md §4.4).
pub const DEFAULT_CPU_MS_PER_TICK: f64 = 0.5;
/// Default live thread cap per resource (scripting.md §4.4).
pub const DEFAULT_THREADS: u32 = 64;

/// Per-resource limits declared in `[limits]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Memory cap in MiB.
    pub memory_mb: u32,
    /// CPU slice in milliseconds per tick.
    pub cpu_ms_per_tick: f64,
    /// Maximum live threads/coroutines.
    pub threads: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_mb: DEFAULT_MEMORY_MB,
            cpu_ms_per_tick: DEFAULT_CPU_MS_PER_TICK,
            threads: DEFAULT_THREADS,
        }
    }
}

impl Limits {
    /// Names of fields raised above the §4 defaults, for the operator-grant check in M6-010.
    pub fn above_defaults(&self) -> Vec<&'static str> {
        let mut fields = Vec::new();
        if self.memory_mb > DEFAULT_MEMORY_MB {
            fields.push("memory_mb");
        }
        if self.cpu_ms_per_tick > DEFAULT_CPU_MS_PER_TICK {
            fields.push("cpu_ms_per_tick");
        }
        if self.threads > DEFAULT_THREADS {
            fields.push("threads");
        }
        fields
    }
}

pub(super) fn parse_limits(table: &toml::Table) -> Result<Limits> {
    reject_unknown_keys(
        table,
        &["memory_mb", "cpu_ms_per_tick", "threads"],
        "limits",
    )?;
    let defaults = Limits::default();
    let memory_mb = optional_u32(table, "memory_mb")?.unwrap_or(defaults.memory_mb);
    if memory_mb == 0 {
        return Err(Error::Manifest {
            key: "limits".to_owned(),
            reason: "memory_mb must be at least 1".to_owned(),
        });
    }
    let cpu_ms_per_tick =
        optional_float(table, "cpu_ms_per_tick")?.unwrap_or(defaults.cpu_ms_per_tick);
    if !cpu_ms_per_tick.is_finite() || cpu_ms_per_tick <= 0.0 {
        return Err(Error::Manifest {
            key: "limits".to_owned(),
            reason: "cpu_ms_per_tick must be a finite number greater than 0".to_owned(),
        });
    }
    let threads = optional_u32(table, "threads")?.unwrap_or(defaults.threads);
    if threads == 0 {
        return Err(Error::Manifest {
            key: "limits".to_owned(),
            reason: "threads must be at least 1".to_owned(),
        });
    }
    Ok(Limits {
        memory_mb,
        cpu_ms_per_tick,
        threads,
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_CPU_MS_PER_TICK, DEFAULT_MEMORY_MB, DEFAULT_THREADS, Limits};
    use crate::manifest::Manifest;

    fn base(extra: &str) -> String {
        format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
    }

    #[test]
    fn defaults_match_section_four() {
        let limits = Limits::default();
        assert_eq!(limits.memory_mb, DEFAULT_MEMORY_MB);
        assert_eq!(limits.cpu_ms_per_tick, DEFAULT_CPU_MS_PER_TICK);
        assert_eq!(limits.threads, DEFAULT_THREADS);
        assert!(limits.above_defaults().is_empty());
    }

    #[test]
    fn parses_lowered_and_raised_limits_and_reports_raises() {
        let manifest = Manifest::parse(&base(
            "[limits]\nmemory_mb = 4\ncpu_ms_per_tick = 0.25\nthreads = 32\n",
        ))
        .unwrap();
        assert_eq!(manifest.limits.memory_mb, 4);
        assert_eq!(manifest.limits.cpu_ms_per_tick, 0.25);
        assert_eq!(manifest.limits.threads, 32);
        assert!(manifest.limits.above_defaults().is_empty());

        for (line, field) in [
            ("memory_mb = 64", "memory_mb"),
            ("cpu_ms_per_tick = 0.75", "cpu_ms_per_tick"),
            ("threads = 128", "threads"),
        ] {
            let manifest = Manifest::parse(&base(&format!("[limits]\n{line}\n"))).unwrap();
            assert_eq!(manifest.limits.above_defaults(), vec![field]);
        }

        let manifest = Manifest::parse(&base(
            "[limits]\nmemory_mb = 64\ncpu_ms_per_tick = 0.75\nthreads = 128\n",
        ))
        .unwrap();
        assert_eq!(manifest.limits.memory_mb, 64);
        assert_eq!(manifest.limits.cpu_ms_per_tick, 0.75);
        assert_eq!(manifest.limits.threads, 128);
        assert_eq!(
            manifest.limits.above_defaults(),
            vec!["memory_mb", "cpu_ms_per_tick", "threads"]
        );
    }

    #[test]
    fn rejects_zero_limits_and_non_finite_cpu() {
        for line in [
            "memory_mb = 0",
            "cpu_ms_per_tick = 0.0",
            "cpu_ms_per_tick = -0.5",
            "cpu_ms_per_tick = nan",
            "cpu_ms_per_tick = inf",
            "threads = 0",
        ] {
            let err = Manifest::parse(&base(&format!("[limits]\n{line}\n"))).unwrap_err();
            assert!(err.to_string().contains("limits"), "{err}");
            assert!(
                err.to_string().contains(line.split(' ').next().unwrap()),
                "{err}"
            );
        }
    }

    #[test]
    fn rejects_unknown_key_in_limits() {
        let err = Manifest::parse(&base("[limits]\nmemory_mb = 4\nextra = 1\n")).unwrap_err();
        assert!(err.to_string().contains("unknown key extra"), "{err}");
        assert!(err.to_string().contains("limits"), "{err}");
    }
}
