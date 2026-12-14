//! Non-blocking `tracing` setup for every SixM binary.
//!
//! One `tracing::info!` startup line must never stall the hot path: the file
//! writer runs on a background thread behind a bounded lossy queue, so a
//! stalled disk drops lines and counts them instead of blocking the caller.

mod filter;
mod guard;
mod layer;
pub mod throttle;

pub use guard::LoggingGuard;
pub use throttle::Throttle;

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};
use tracing_subscriber::{EnvFilter, Registry, prelude::__tracing_subscriber_SubscriberExt};

use crate::paths::Role;
use filter::{DEFAULT_FILTER, default_filter, resolve_directives};
use layer::{CountingWriter, console_layer, debug_string_layer, file_layer, open_file_writer};

/// How a binary wants logging configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSettings {
    /// `RUST_LOG`-style directives; `None` falls back to `SIXM_LOG`, then default.
    pub filter: Option<String>,
    /// Log directory override; `None` uses `log_dir(role)`.
    pub dir: Option<PathBuf>,
    /// Whether to log to the rolling file.
    pub file: bool,
    /// Whether to log to stderr.
    pub console: bool,
    /// Kept for the rotation issue (M0-009); not consumed yet.
    pub max_file_mb: u32,
    /// Kept for the rotation issue (M0-009); not consumed yet.
    pub max_dir_mb: u32,
    /// Kept for the rotation issue (M0-009); not consumed yet.
    pub retention_days: u32,
    /// Bounded queue depth; clamped to at least 1.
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

/// Initialise process-wide logging for `role`. `Err` only on double-init
/// (programmer error); an unwritable log directory falls back to console.
pub fn init(role: Role, settings: &LogSettings) -> sixm_telemetry::Result<LoggingGuard> {
    let env = std::env::var_os("SIXM_LOG").and_then(|value| value.into_string().ok());
    install(role, settings, env.as_deref(), None)
}

/// Test/bench seam: like [`init`] but the file layer writes to `writer`
/// instead of the rolling file (`settings.file`/`dir` ignored); console honored.
#[doc(hidden)]
pub fn init_with_writer<W: io::Write + Send + 'static>(
    role: Role,
    settings: &LogSettings,
    writer: W,
) -> sixm_telemetry::Result<LoggingGuard> {
    let env = std::env::var_os("SIXM_LOG").and_then(|value| value.into_string().ok());
    install(
        role,
        settings,
        env.as_deref(),
        Some(Box::new(writer) as Box<dyn Write + Send>),
    )
}

#[allow(clippy::too_many_lines)]
fn install(
    role: Role,
    settings: &LogSettings,
    env: Option<&str>,
    writer_override: Option<Box<dyn Write + Send>>,
) -> sixm_telemetry::Result<LoggingGuard> {
    let directives = resolve_directives(env, settings.filter.as_deref(), role);
    let mut filter_fallback = false;
    let env_filter = match EnvFilter::try_new(&directives) {
        Ok(filter) => filter,
        Err(_) => {
            filter_fallback = true;
            EnvFilter::new(default_filter(role))
        }
    };

    let write_errors = Arc::new(AtomicU64::new(0));
    let mut log_file: Option<PathBuf> = None;
    let mut file_error: Option<String> = None;
    let mut pipeline: Option<(NonBlocking, WorkerGuard)> = None;

    if let Some(writer) = writer_override {
        let counting = CountingWriter::new(writer, Arc::clone(&write_errors));
        let (non_blocking, guard) = NonBlockingBuilder::default()
            .buffered_lines_limit(settings.queue_lines.max(1))
            .lossy(true)
            .finish(counting);
        pipeline = Some((non_blocking, guard));
    } else if settings.file {
        match open_file_writer(role, settings) {
            Ok((appender, path)) => {
                let counting = CountingWriter::new(
                    Box::new(appender) as Box<dyn Write + Send>,
                    Arc::clone(&write_errors),
                );
                let (non_blocking, guard) = NonBlockingBuilder::default()
                    .buffered_lines_limit(settings.queue_lines.max(1))
                    .lossy(true)
                    .finish(counting);
                pipeline = Some((non_blocking, guard));
                log_file = Some(path);
            }
            Err(error) => {
                file_error = Some(error.to_string());
            }
        }
    }

    let file_layer_opt = pipeline
        .as_ref()
        .map(|(non_blocking, _)| file_layer(non_blocking.clone()));
    // Flow 5 console-only fallback: a failed file open forces console on.
    let console_on = settings.console || file_error.is_some();
    let console_layer_opt = console_on.then(console_layer);
    let debug_layer_opt =
        (role == Role::Client && cfg!(all(windows, debug_assertions))).then(debug_string_layer);

    let subscriber = Registry::default()
        .with(env_filter)
        .with(file_layer_opt)
        .with(console_layer_opt)
        .with(debug_layer_opt);
    tracing::subscriber::set_global_default(subscriber).map_err(|_| {
        sixm_telemetry::Error::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "logging already initialised",
        ))
    })?;

    if let Some(error) = file_error {
        tracing::warn!(error = %error, "log file unavailable; logging to console only");
    }
    if filter_fallback {
        tracing::warn!(
            requested = %directives,
            fallback = %DEFAULT_FILTER,
            "invalid log filter; using default"
        );
    }

    let (non_blocking, worker_guard) = match pipeline {
        Some((non_blocking, guard)) => (Some(non_blocking), Some(guard)),
        None => (None, None),
    };
    Ok(LoggingGuard::new(
        worker_guard,
        non_blocking,
        write_errors,
        log_file,
    ))
}

#[cfg(test)]
mod tests {
    use super::{LogSettings, init};
    use crate::paths::Role;

    #[test]
    fn unwritable_dir_falls_back_to_console() {
        // The warning goes to stderr; in-process capture is not possible, so
        // this test asserts the fallback state on the guard.
        let root = std::env::temp_dir().join(format!(
            "sixm-log-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&root).expect("create temp root");
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"block").expect("write blocker file");
        let settings = LogSettings {
            dir: Some(blocker.join("logs")),
            file: true,
            ..LogSettings::default()
        };
        let guard = init(Role::Server, &settings).expect("init falls back to console");
        assert!(guard.log_file().is_none());
        assert_eq!(guard.dropped_lines(), 0);
        assert_eq!(guard.write_errors(), 0);
        std::fs::remove_dir_all(&root).ok();
    }
}
