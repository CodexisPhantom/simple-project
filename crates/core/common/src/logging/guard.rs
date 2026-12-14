//! The guard returned by [`crate::logging::init`]: owns the background writer
//! task and reports its health.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};

/// Keeps logging alive: dropping it flushes the queue, shuts the background
/// task down and joins it. Reports dropped lines and write errors.
pub struct LoggingGuard {
    /// Held for its `Drop`: flushes the queue and joins the worker thread.
    _worker_guard: Option<WorkerGuard>,
    non_blocking: Option<NonBlocking>,
    write_errors: Arc<AtomicU64>,
    log_file: Option<PathBuf>,
}

impl LoggingGuard {
    pub(crate) fn new(
        worker_guard: Option<WorkerGuard>,
        non_blocking: Option<NonBlocking>,
        write_errors: Arc<AtomicU64>,
        log_file: Option<PathBuf>,
    ) -> Self {
        Self {
            _worker_guard: worker_guard,
            non_blocking,
            write_errors,
            log_file,
        }
    }

    /// Best-effort flush of the non-blocking handle. The full drain happens
    /// on drop, when the worker guard flushes, shuts down and joins.
    pub fn flush(&self) {
        if let Some(handle) = self.non_blocking.as_ref() {
            let mut owned = handle.clone();
            let _ = std::io::Write::flush(&mut owned);
        }
    }

    /// Lines dropped because the queue was full (lossy mode).
    pub fn dropped_lines(&self) -> u64 {
        self.non_blocking
            .as_ref()
            .map_or(0, |handle| handle.error_counter().dropped_lines() as u64)
    }

    /// Failed writes to the underlying writer.
    pub fn write_errors(&self) -> u64 {
        self.write_errors.load(Ordering::Relaxed)
    }

    /// The log file in use, if file logging is active.
    pub fn log_file(&self) -> Option<&Path> {
        self.log_file.as_deref()
    }
}
