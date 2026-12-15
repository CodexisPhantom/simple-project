//! The writers behind the single formatting layer: file, console and the debug-string seam.
//!
//! Every formatted line enters one bounded non-blocking ring; the writer thread fans it out
//! to the sinks. One global [`tracing_subscriber::EnvFilter`] shared by all sinks is installed
//! below the formatting layer, so an event is filtered once and formatted once.
//!
//! # Debug-string deviation
//!
//! A real `OutputDebugStringW` transport needs unsafe FFI, and `sixm-common` forbids unsafe
//! (architecture convention 4), so [`DebugStringWriter`] is a discarding seam for `Role::Client`
//! developer builds on Windows. The real transport belongs to the `sixm-host` adapter (M1).

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_appender::non_blocking::NonBlocking;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

use super::LogSettings;
use super::guard::FlushSignal;
use crate::paths::{Role, log_dir};

/// Inputs for the fan-out writer behind the ring.
pub(crate) struct LayerConfig {
    /// The opened log file, if file logging is on.
    pub file: Option<File>,
    /// Write lines to stderr.
    pub console: bool,
    /// Enable the debug-string sink seam (Windows developer builds, client role).
    pub debug_output: bool,
    /// Test-only capture sink; `None` in production.
    pub capture: Option<Arc<Mutex<Vec<u8>>>>,
    /// Shared failed-write counter exposed by [`crate::LoggingGuard::write_errors`].
    pub write_errors: Arc<AtomicU64>,
    /// Flush marker acknowledgement shared with the guard.
    pub flush_signal: Arc<FlushSignal>,
}

/// The single `Write` behind the ring: the writer thread writes each line here, and this
/// fans it out to the file and console. On a file write error it stops using the file, counts
/// the error, and writes one warning line to the console (observability.md P4 flow 4).
pub(crate) struct LogWriter {
    file: Option<File>,
    console: bool,
    debug: Option<DebugStringWriter>,
    capture: Option<Arc<Mutex<Vec<u8>>>>,
    write_errors: Arc<AtomicU64>,
    flush_signal: Arc<FlushSignal>,
}

impl LogWriter {
    pub(crate) fn new(config: LayerConfig) -> Self {
        Self {
            file: config.file,
            console: config.console,
            debug: config.debug_output.then(DebugStringWriter::default),
            capture: config.capture,
            write_errors: config.write_errors,
            flush_signal: config.flush_signal,
        }
    }

    fn record_error(&self) {
        self.write_errors.fetch_add(1, Ordering::Relaxed);
    }

    fn write_line(&mut self, buf: &[u8]) {
        if let Some(token) = FlushSignal::parse_marker(buf) {
            self.flush_signal.complete(token);
            return;
        }
        if let Some(mut file) = self.file.take() {
            match file.write_all(buf) {
                Ok(()) => self.file = Some(file),
                Err(error) => {
                    self.record_error();
                    let warning = format!(
                        "WARN sixm_common::logging: log file write failed: {error}; \
                         continuing on console only\n"
                    );
                    self.write_console(warning.as_bytes());
                }
            }
        }
        self.write_console(buf);
        if let Some(capture) = self.capture.as_ref() {
            let mut buffer = capture
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            buffer.extend_from_slice(buf);
        }
        if let Some(debug) = self.debug.as_mut() {
            debug.emit(buf);
        }
    }

    fn write_console(&self, buf: &[u8]) {
        if !self.console {
            return;
        }
        let mut stderr = io::stderr().lock();
        if stderr.write_all(buf).and_then(|()| stderr.flush()).is_err() {
            self.record_error();
        }
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_line(buf);
        Ok(buf.len())
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.write_line(buf);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut()
            && file.flush().is_err()
        {
            self.record_error();
        }
        Ok(())
    }
}

/// Open `<dir>/<role>-<pid>.<YYYY-MM-DD>.log` for append, creating the directory if needed.
///
/// Daily rotation, the retention sweep and the size safety net are M0-009; this item only
/// establishes the §2.3 file name and path now.
pub(crate) fn open_log_file(role: Role, settings: &LogSettings) -> io::Result<(File, PathBuf)> {
    let dir = settings.dir.clone().unwrap_or_else(|| log_dir(role));
    std::fs::create_dir_all(&dir)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let path = dir.join(log_file_name(role, std::process::id(), now.as_secs()));
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    Ok((file, path))
}

/// The §2.3 file name: `<role>-<pid>.<YYYY-MM-DD>.log` in UTC.
pub(crate) fn log_file_name(role: Role, pid: u32, unix_secs: u64) -> String {
    format!(
        "{}-{}.{}.log",
        role.as_str(),
        pid,
        utc_date_from_unix_seconds(unix_secs)
    )
}

fn utc_date_from_unix_seconds(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// The single layer: formats one compact line per enabled event into a reused thread-local
/// buffer and pushes it into the bounded ring as one message.
///
/// The compact shape is `<LEVEL> <target>: <fields>\n`; no timestamp, keeping an enabled event
/// inside the §2.4 per-event budget (the date is in the file name; rotation lands in M0-009).
/// One filter sits below this layer and is evaluated once per event (observability.md §2.2).
pub(crate) struct FormatLayer {
    writer: NonBlocking,
    enqueue_lock: Arc<RwLock<()>>,
}

impl FormatLayer {
    pub(crate) fn new(writer: NonBlocking, enqueue_lock: Arc<RwLock<()>>) -> Self {
        Self {
            writer,
            enqueue_lock,
        }
    }
}

struct ThreadState {
    line: String,
    writer: NonBlocking,
}

impl<S> Layer<S> for FormatLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        thread_local! {
            static STATE: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
        }
        STATE.with(|state| {
            let mut slot = state.borrow_mut();
            let state = slot.get_or_insert_with(|| ThreadState {
                line: String::with_capacity(160),
                writer: self.writer.clone(),
            });
            state.line.clear();
            let metadata = event.metadata();
            state.line.push_str(metadata.level().as_str());
            state.line.push(' ');
            state.line.push_str(metadata.target());
            state.line.push_str(": ");
            let mut visitor = LineVisitor {
                line: &mut state.line,
            };
            event.record(&mut visitor);
            state.line.push('\n');
            let _enqueue = self
                .enqueue_lock
                .read()
                .unwrap_or_else(|error| error.into_inner());
            let _ = state.writer.write_all(state.line.as_bytes());
        });
    }
}

struct LineVisitor<'a> {
    line: &'a mut String,
}

impl Visit for LineVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.line.push_str(value);
        } else {
            use std::fmt::Write as _;
            let _ = write!(self.line, " {}={value:?}", field.name());
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        use std::fmt::Write as _;
        let _ = write!(self.line, " {}={value}", field.name());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        if field.name() == "message" {
            let _ = write!(self.line, "{value:?}");
        } else {
            let _ = write!(self.line, " {}={value:?}", field.name());
        }
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        use std::fmt::Write as _;
        if field.name() == "message" {
            let _ = write!(self.line, "{value}");
        } else {
            let _ = write!(self.line, " {}={value}", field.name());
        }
    }
}

/// Discarding stand-in for the future `OutputDebugStringW` transport (see module doc).
///
/// The real transport is provided by the `sixm-host` adapter in M1; this seam exists so the
/// console/file contract and the filter are in place for `Role::Client` dev builds now.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DebugStringWriter;

impl DebugStringWriter {
    fn emit(&mut self, buf: &[u8]) {
        let _ = self.write_all(buf);
    }
}

impl Write for DebugStringWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Role, log_file_name, utc_date_from_unix_seconds};

    #[test]
    fn log_file_name_has_role_pid_and_utc_date() {
        // 2026-12-14T12:00:00Z
        assert_eq!(
            log_file_name(Role::Server, 4242, 1_797_249_600),
            "server-4242.2026-12-14.log"
        );
        assert_eq!(utc_date_from_unix_seconds(0), "1970-01-01");
        assert_eq!(
            log_file_name(Role::Client, 7, 1_709_164_800),
            "client-7.2024-02-29.log"
        );
    }
}
