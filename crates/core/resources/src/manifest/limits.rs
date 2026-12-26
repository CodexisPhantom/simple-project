//! `[limits]` declarations and the §4 defaults.
//!
//! A manifest may lower its per-resource limits. A request above the server/client defaults needs an
//! operator grant in `server.toml`, which sets the [`LimitCaps`]. Parsing only rejects values that
//! cannot be limits at all; [`LimitCaps::check`] is for the start of the resource.

use super::table::{optional_float, optional_u32, reject_unknown_keys};
use crate::error::{Error, Result};

/// Default server memory cap in MiB (scripting.md §4.3).
pub const DEFAULT_MEMORY_MB: u32 = 16;
/// Default CPU deadline in milliseconds per tick (scripting.md §4.4).
pub const DEFAULT_CPU_MS_PER_TICK: f64 = 0.5;
/// Coroutines a resource may have alive on a server without `[resources] max_threads` (scripting.md §4.4).
/// Each one that waits takes about 2 KB of the memory of its resource, which is the real bound. A
/// client has its own, lower limit.
pub const DEFAULT_THREADS: u32 = 4096;

/// Per-resource limits declared in `[limits]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Memory cap in MiB.
    pub memory_mb: u32,
    /// CPU slice in milliseconds per tick.
    pub cpu_ms_per_tick: f64,
    /// Maximum live threads/coroutines. Without it the resource has what the side it runs on
    /// allows.
    pub threads: Option<u32>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_mb: DEFAULT_MEMORY_MB,
            cpu_ms_per_tick: DEFAULT_CPU_MS_PER_TICK,
            threads: None,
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
        if self.threads.is_some_and(|it| it > DEFAULT_THREADS) {
            fields.push("threads");
        }
        fields
    }
}

/// How far the `[limits]` of a resource may go on this server. The defaults allow no raise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimitCaps {
    /// Highest `memory_mb`.
    pub memory_mb: u32,
    /// Highest `cpu_ms_per_tick`.
    pub cpu_ms_per_tick: f64,
    /// Highest `threads`.
    pub threads: u32,
}

impl Default for LimitCaps {
    fn default() -> Self {
        Self {
            memory_mb: DEFAULT_MEMORY_MB,
            cpu_ms_per_tick: DEFAULT_CPU_MS_PER_TICK,
            threads: DEFAULT_THREADS,
        }
    }
}

impl LimitCaps {
    /// Refuses limits above the caps, so that a resource fails when it starts and not when it
    /// first needs what it asked for. The error shows the `server.toml` lines that raise the cap.
    pub fn check(&self, limits: &Limits) -> Result<()> {
        let above = |field: &'static str, asked: f64, cap: f64| {
            if asked <= cap {
                return Ok(());
            }
            Err(Error::LimitAboveCap { field, asked, cap })
        };
        above("memory_mb", limits.memory_mb.into(), self.memory_mb.into())?;
        above(
            "cpu_ms_per_tick",
            limits.cpu_ms_per_tick,
            self.cpu_ms_per_tick,
        )?;
        limits.threads.map_or(Ok(()), |threads| {
            above("threads", threads.into(), self.threads.into())
        })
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
    let threads = optional_u32(table, "threads")?;
    if threads == Some(0) {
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
    use super::{DEFAULT_CPU_MS_PER_TICK, DEFAULT_MEMORY_MB, DEFAULT_THREADS, LimitCaps, Limits};
    use crate::manifest::Manifest;

    fn base(extra: &str) -> String {
        format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
    }

    #[test]
    fn defaults_match_section_four() {
        let limits = Limits::default();
        assert_eq!(limits.memory_mb, DEFAULT_MEMORY_MB);
        assert_eq!(limits.cpu_ms_per_tick, DEFAULT_CPU_MS_PER_TICK);
        assert_eq!(limits.threads, None);
        assert_eq!(LimitCaps::default().threads, DEFAULT_THREADS);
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
        assert_eq!(manifest.limits.threads, Some(32));
        assert!(manifest.limits.above_defaults().is_empty());

        for (line, field) in [
            ("memory_mb = 64", "memory_mb"),
            ("cpu_ms_per_tick = 0.75", "cpu_ms_per_tick"),
            ("threads = 8192", "threads"),
        ] {
            let manifest = Manifest::parse(&base(&format!("[limits]\n{line}\n"))).unwrap();
            assert_eq!(manifest.limits.above_defaults(), vec![field]);
        }

        let manifest = Manifest::parse(&base(
            "[limits]\nmemory_mb = 64\ncpu_ms_per_tick = 0.75\nthreads = 8192\n",
        ))
        .unwrap();
        assert_eq!(manifest.limits.memory_mb, 64);
        assert_eq!(manifest.limits.cpu_ms_per_tick, 0.75);
        assert_eq!(manifest.limits.threads, Some(8192));
        assert_eq!(
            manifest.limits.above_defaults(),
            vec!["memory_mb", "cpu_ms_per_tick", "threads"]
        );
    }

    #[test]
    fn a_raise_above_the_cap_is_refused_with_the_cap() {
        let caps = LimitCaps::default();
        assert!(caps.check(&Limits::default()).is_ok());
        let asks = Limits {
            memory_mb: 64,
            ..Limits::default()
        };
        let refused = caps.check(&asks).unwrap_err().to_string();
        assert_eq!(
            refused,
            "[limits] memory_mb = 64 is above the cap of 16. server.toml can allow it:\n\
             [resources]\nmax_memory_mb = 64"
        );
        let raised = LimitCaps {
            memory_mb: 64,
            ..caps
        };
        assert!(raised.check(&asks).is_ok());
        for asks in [
            Limits {
                cpu_ms_per_tick: 0.75,
                ..Limits::default()
            },
            Limits {
                threads: Some(DEFAULT_THREADS + 1),
                ..Limits::default()
            },
        ] {
            assert!(raised.check(&asks).is_err(), "{asks:?}");
        }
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
