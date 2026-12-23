//! Non-blocking `tracing` setup for every SixM binary.
//!
//! One global [`EnvFilter`] sits below a single formatting layer; formatted lines go into a
//! bounded [`tracing_appender::non_blocking`] ring (4096 lines by default) and a writer thread
//! fans them out to the file, the console and (on Windows developer builds) the debug-string
//! sink. A full ring drops and counts lines instead of blocking the caller; a failed file sink
//! stops and counts write errors while the console keeps working (observability.md §2.4,
//! P4 flows 4 and 5). [`sweep`] runs the retention pass at startup and on demand; file naming,
//! daily rotation and the per-file split live in [`rotation`].

mod filter;
mod guard;
mod layer;
pub mod rotation;
pub mod throttle;

pub use guard::LoggingGuard;
use guard::{FlushSignal, GuardMetrics};
pub use rotation::{SweepOptions, SweepReport, utc_minute};
pub use throttle::Throttle;

use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};

use tracing_appender::non_blocking::NonBlockingBuilder;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Registry as SubscriberRegistry;
use tracing_subscriber::layer::SubscriberExt;

use sixm_telemetry::metrics::{Registry as MetricsRegistry, names};

use crate::paths::Role;
use filter::{DEFAULT_FILTER, default_filter, resolve_directives};
use layer::{FormatLayer, LayerConfig, LogWriter};
use rotation::open_log_file;

/// How a binary wants logging configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSettings {
    /// `RUST_LOG`-style directives used when `SIXM_LOG` is unset; `None` falls back to the
    /// role default.
    pub filter: Option<String>,
    /// Log directory override; `None` uses `paths::log_dir(role)`.
    pub dir: Option<PathBuf>,
    /// Whether to write a log file.
    pub file: bool,
    /// Whether to write to the console (stderr).
    pub console: bool,
    /// Maximum log file size in MiB; a larger file is split into `.2`, `.3` parts.
    pub max_file_mb: u32,
    /// Maximum log directory size in MiB; the retention sweep trims oldest first above it.
    pub max_dir_mb: u32,
    /// Days of log files retained by the retention sweep.
    pub retention_days: u32,
    /// Bounded ring depth in lines; clamped to at least 1.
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

/// Initialise process-wide logging for `role`.
///
/// `Err` is reserved for a second initialisation in the same process; an unwritable log
/// directory returns `Ok` with `guard.log_file() == None` and logs one warning with the OS
/// error (observability.md P4 flow 5).
pub fn init(role: Role, settings: &LogSettings) -> sixm_telemetry::Result<LoggingGuard> {
    let env = std::env::var_os("SIXM_LOG").and_then(|value| value.into_string().ok());
    install(role, settings, env.as_deref(), None)
}

/// Run the retention sweep for `role` now, protecting this process's current log
/// file. [`init`] calls this once at startup; the launcher calls it on demand
/// before building a diagnostic report bundle (observability.md §2.3).
pub fn sweep(role: Role, settings: &LogSettings, current_session: Option<u64>) -> SweepReport {
    let current_file = rotation::current_log_path(role, settings);
    rotation::sweep_for_role(role, settings, Some(&current_file), current_session)
}

#[cfg(test)]
fn init_with_capture(
    role: Role,
    settings: &LogSettings,
    capture: Arc<std::sync::Mutex<Vec<u8>>>,
) -> sixm_telemetry::Result<LoggingGuard> {
    let env = std::env::var_os("SIXM_LOG").and_then(|value| value.into_string().ok());
    install(role, settings, env.as_deref(), Some(capture))
}

fn install(
    role: Role,
    settings: &LogSettings,
    env: Option<&str>,
    capture: Option<Arc<std::sync::Mutex<Vec<u8>>>>,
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

    let metrics_registry = MetricsRegistry::new();
    let dropped_lines_metric = metrics_registry.counter(names::CLIENT_LOG_LINES_DROPPED_TOTAL)?;
    let write_errors_metric = metrics_registry.counter(names::CLIENT_LOG_WRITE_ERRORS_TOTAL)?;
    let write_errors = Arc::new(AtomicU64::new(0));
    let flush_signal = Arc::new(FlushSignal::new());
    let enqueue_lock = Arc::new(RwLock::new(()));
    let mut log_file: Option<PathBuf> = None;
    let mut file_error: Option<String> = None;
    let mut file = None;

    if settings.file {
        match open_log_file(role, settings) {
            Ok((opened, path)) => {
                file = Some(opened);
                log_file = Some(path);
            }
            Err(error) => {
                file_error = Some(error.to_string());
            }
        }
    }

    // §2.1: a client DLL has no console unless the process has one. Flow 5: a failed file
    // open falls back to console-only.
    let wants_console = settings.console && (role != Role::Client || io::stderr().is_terminal());
    let console_on = wants_console || file_error.is_some();
    let debug_output_on = role == Role::Client && cfg!(all(windows, debug_assertions));

    let config = LayerConfig {
        file,
        console: console_on,
        debug_output: debug_output_on,
        capture,
        write_errors: Arc::clone(&write_errors),
        flush_signal: Arc::clone(&flush_signal),
    };
    let (non_blocking, worker_guard) = NonBlockingBuilder::default()
        .buffered_lines_limit(settings.queue_lines.max(1))
        .lossy(true)
        .thread_name("sixm-log-writer")
        .finish(LogWriter::new(config));
    let layer = FormatLayer::new(non_blocking.clone(), Arc::clone(&enqueue_lock));

    let subscriber = SubscriberRegistry::default().with(env_filter).with(layer);
    tracing::subscriber::set_global_default(subscriber).map_err(|_| {
        sixm_telemetry::Error::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "logging already initialised",
        ))
    })?;

    if let Some(error) = &file_error {
        let dir = settings
            .dir
            .clone()
            .unwrap_or_else(|| crate::paths::log_dir(role));
        tracing::warn!(
            path = %dir.display(),
            error = %error,
            "log directory is not writable; falling back to console only"
        );
    }
    if filter_fallback {
        tracing::warn!(
            requested = %directives,
            fallback = %DEFAULT_FILTER,
            "invalid log filter; using the role default"
        );
    }

    // Sweep only when file logging opened cleanly: a failed open means the log dir is
    // unusable (or not ours to touch), and sweeping would emit a second warning.
    if settings.file && file_error.is_none() {
        sweep(role, settings, None);
    }

    Ok(LoggingGuard::new(
        Some(worker_guard),
        Some(non_blocking),
        write_errors,
        log_file,
        flush_signal,
        enqueue_lock,
        GuardMetrics {
            registry: metrics_registry,
            dropped_lines: dropped_lines_metric,
            write_errors: write_errors_metric,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::{LogSettings, init_with_capture};
    use crate::paths::Role;
    use std::sync::{Arc, Mutex};

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!("sixm-common-{tag}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn defaults_match_documented_numbers() {
        let settings = LogSettings::default();
        assert_eq!(settings.queue_lines, 4096);
        assert_eq!(settings.max_file_mb, 64);
        assert_eq!(settings.max_dir_mb, 200);
        assert_eq!(settings.retention_days, 7);
        assert!(settings.file);
        assert!(settings.console);
        assert!(settings.filter.is_none());
        assert!(settings.dir.is_none());
    }

    #[test]
    fn unwritable_dir_falls_back_to_console() {
        // A regular file in the path makes directory creation fail with an OS error on
        // every platform (a read-only directory is not enforced on Windows the same way).
        let root = temp_root("unwritable");
        std::fs::create_dir_all(&root).expect("create temp root");
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"not a directory").expect("write blocker");
        let bad_dir = blocker.join("logs");
        let expected_error = std::fs::create_dir_all(&bad_dir)
            .expect_err("create_dir_all must fail under a regular file")
            .to_string();

        let capture = Arc::new(Mutex::new(Vec::new()));
        let settings = LogSettings {
            dir: Some(bad_dir),
            file: true,
            console: true,
            // The sweeps of the tests beside this one log at `info`, and into the same subscriber.
            filter: Some("warn".to_owned()),
            ..LogSettings::default()
        };
        let guard = init_with_capture(Role::Server, &settings, Arc::clone(&capture))
            .expect("init falls back to console and returns Ok");
        assert!(guard.log_file().is_none());
        assert_eq!(guard.dropped_lines(), 0);
        assert_eq!(guard.write_errors(), 0);
        guard.flush();

        let captured = String::from_utf8(capture.lock().expect("capture lock").clone())
            .expect("utf-8 log line");
        let lines: Vec<&str> = captured.lines().collect();
        assert_eq!(lines.len(), 1, "expected one warning, got {captured:?}");
        assert!(lines[0].contains("WARN"), "{captured:?}");
        assert!(
            lines[0].contains(&expected_error),
            "warning must carry the OS error {expected_error:?}: {captured:?}"
        );

        drop(guard);
        std::fs::remove_dir_all(&root).ok();
    }
}
