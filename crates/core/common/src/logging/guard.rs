//! The guard returned by [`crate::logging::init`]: owns the background writer thread and
//! reports its health.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};

use sixm_telemetry::metrics::{Counter, Registry, Sample};
use std::time::{Duration, Instant};

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};

const FLUSH_PREFIX: &[u8] = b"\0SIXM_FLUSH:";
const FLUSH_SUFFIX: u8 = 0;

/// Orders [`LoggingGuard::flush`] behind the lines already in the ring: a marker line is sent
/// through the same non-blocking channel, and the writer thread acknowledges it after writing
/// every earlier line (observability.md §2.3).
pub(crate) struct FlushSignal {
    requested: AtomicU64,
    processed: AtomicU64,
    lock: Mutex<()>,
    ready: Condvar,
}

impl FlushSignal {
    pub(crate) fn new() -> Self {
        Self {
            requested: AtomicU64::new(0),
            processed: AtomicU64::new(0),
            lock: Mutex::new(()),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn begin(&self) -> u64 {
        self.requested.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn complete(&self, token: u64) {
        self.processed.fetch_max(token, Ordering::AcqRel);
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        self.ready.notify_all();
    }

    pub(crate) fn wait_until(&self, token: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.processed.load(Ordering::Acquire) >= token {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
            if self.processed.load(Ordering::Acquire) >= token {
                return true;
            }
            let (_guard, result) = self
                .ready
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|error| error.into_inner());
            if result.timed_out() && self.processed.load(Ordering::Acquire) < token {
                return false;
            }
        }
    }

    pub(crate) fn marker(token: u64) -> String {
        format!("\0SIXM_FLUSH:{token}\0")
    }

    pub(crate) fn parse_marker(buf: &[u8]) -> Option<u64> {
        let body = buf.strip_prefix(FLUSH_PREFIX)?;
        let body = body.strip_suffix(&[FLUSH_SUFFIX])?;
        std::str::from_utf8(body).ok()?.parse().ok()
    }
}

pub(crate) struct GuardMetrics {
    pub(crate) registry: Registry,
    pub(crate) dropped_lines: Counter,
    pub(crate) write_errors: Counter,
}

/// Keeps logging alive: dropping it flushes the ring and shuts the writer thread down.
pub struct LoggingGuard {
    /// Held for its `Drop`: drains the ring and stops the writer thread.
    _worker_guard: Option<WorkerGuard>,
    non_blocking: Option<NonBlocking>,
    write_errors: Arc<AtomicU64>,
    log_file: Option<PathBuf>,
    flush_signal: Arc<FlushSignal>,
    enqueue_lock: Arc<RwLock<()>>,
    internal_drops: AtomicU64,
    metrics: GuardMetrics,
    metrics_publish_lock: Mutex<()>,
}

impl LoggingGuard {
    pub(crate) fn new(
        worker_guard: Option<WorkerGuard>,
        non_blocking: Option<NonBlocking>,
        write_errors: Arc<AtomicU64>,
        log_file: Option<PathBuf>,
        flush_signal: Arc<FlushSignal>,
        enqueue_lock: Arc<RwLock<()>>,
        metrics: GuardMetrics,
    ) -> Self {
        Self {
            _worker_guard: worker_guard,
            non_blocking,
            write_errors,
            log_file,
            flush_signal,
            enqueue_lock,
            internal_drops: AtomicU64::new(0),
            metrics,
            metrics_publish_lock: Mutex::new(()),
        }
    }

    /// Drain the ring up to this call: sends a marker line through the non-blocking channel and
    /// waits (bounded at one second) for the writer thread to process every earlier line.
    /// Dropping the guard also drains the ring.
    pub fn flush(&self) {
        let Some(handle) = self.non_blocking.as_ref() else {
            return;
        };
        let token = self.flush_signal.begin();
        let marker = FlushSignal::marker(token);
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            {
                // Serialize this one queue attempt against event enqueues so a change in the
                // appender's drop counter can be attributed precisely to this control marker.
                let _enqueue = self
                    .enqueue_lock
                    .write()
                    .unwrap_or_else(|error| error.into_inner());
                let before = handle.error_counter().dropped_lines();
                let mut writer = handle.clone();
                let _ = std::io::Write::write_all(&mut writer, marker.as_bytes());
                let after = handle.error_counter().dropped_lines();
                self.internal_drops
                    .fetch_add(after.saturating_sub(before) as u64, Ordering::Relaxed);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let slice = remaining.min(Duration::from_millis(50));
            if self.flush_signal.wait_until(token, slice) {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
    }

    /// Lines dropped because the ring was full (lossy mode).
    pub fn dropped_lines(&self) -> u64 {
        let _enqueue = self
            .enqueue_lock
            .read()
            .unwrap_or_else(|error| error.into_inner());
        self.non_blocking.as_ref().map_or(0, |handle| {
            (handle.error_counter().dropped_lines() as u64)
                .saturating_sub(self.internal_drops.load(Ordering::Relaxed))
        })
    }

    /// Failed writes to the underlying file or console sinks.
    pub fn write_errors(&self) -> u64 {
        self.write_errors.load(Ordering::Relaxed)
    }

    /// Copy the logging counters into the registry and snapshot them.
    ///
    /// Counts are synchronized at snapshot time, away from the enqueue path. This keeps
    /// publishing from adding work or locks to individual log calls.
    pub fn metrics_snapshot(&self, out: &mut Vec<Sample>) {
        let _publish = self
            .metrics_publish_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let dropped = self.dropped_lines();
        let write_errors = self.write_errors();
        self.metrics
            .dropped_lines
            .add(dropped.saturating_sub(self.metrics.dropped_lines.get()));
        self.metrics
            .write_errors
            .add(write_errors.saturating_sub(self.metrics.write_errors.get()));
        self.metrics.registry.snapshot(out);
    }

    /// The registry with the logging counters, for the other metrics of the process: they are in
    /// [`metrics_snapshot`](Self::metrics_snapshot) too.
    pub fn registry(&self) -> &Registry {
        &self.metrics.registry
    }

    /// The log file in use, if file logging is active.
    pub fn log_file(&self) -> Option<&Path> {
        self.log_file.as_deref()
    }
}
