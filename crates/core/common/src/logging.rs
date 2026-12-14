//! Logging settings and the guard glue owned by `sixm-common`.
//!
//! The `tracing` subscriber setup (file/console writers, rotation,
//! retention) belongs to M0-001 and does not exist yet; this module only
//! carries the settings [`LogSettings`] parses from config and the
//! [`LoggingGuard`] handle [`init`] returns. [`init`] currently stores the
//! settings and installs nothing: it creates no directories, opens no
//! files and writes nothing.

use std::path::PathBuf;

/// Logging settings from `[log]` (observability.md §2.3).
///
/// Field defaults are the §2.3 numbers: 64 MiB per file, 200 MiB per
/// directory, 7 days retention, 4096 queued lines; file and console output
/// both on; no filter or directory override unless configured.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct LogSettings {
    /// Tracing filter string, e.g. `"info,sixm=debug"`.
    pub filter: Option<String>,
    /// Log directory override. `None` means the §2.3 role directory.
    pub dir: Option<PathBuf>,
    /// Write log files.
    pub file: bool,
    /// Write to the console.
    pub console: bool,
    /// Per-file cap in MiB.
    pub max_file_mb: u32,
    /// Per-directory cap in MiB.
    pub max_dir_mb: u32,
    /// Keep files this many days.
    pub retention_days: u32,
    /// Bounded queue depth in lines.
    pub queue_lines: usize,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            filter: None,
            dir: None,
            file: true,
            console: true,
            max_file_mb: 64,
            max_dir_mb: 200,
            retention_days: 7,
            queue_lines: 4096,
        }
    }
}

/// Handle returned by [`init`]. Owns a copy of the settings the process
/// started with; dropping it currently has no side effects.
#[derive(Debug, Clone)]
pub struct LoggingGuard {
    role: sixm_telemetry::Role,
    settings: LogSettings,
}

impl LoggingGuard {
    /// Flush buffered log lines. No-op until M0-001 owns the writers.
    pub fn flush(&self) {}

    /// Lines dropped because the queue was full. Always zero for now.
    pub fn dropped_lines(&self) -> u64 {
        0
    }

    /// The settings this guard was created with.
    pub fn settings(&self) -> &LogSettings {
        &self.settings
    }

    /// The role this guard was created for.
    pub fn role(&self) -> sixm_telemetry::Role {
        self.role
    }
}

/// Store the logging settings for `role`.
///
/// Wiring only: keeps a copy in the returned guard and installs no
/// subscriber, so calling it has no observable side effects beyond the
/// returned value. M0-001 takes over the subscriber and writer setup.
pub fn init(role: sixm_telemetry::Role, settings: &LogSettings) -> LoggingGuard {
    LoggingGuard {
        role,
        settings: settings.clone(),
    }
}
