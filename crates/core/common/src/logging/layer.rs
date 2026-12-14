//! The `tracing-subscriber` layers: a daily-rolling file layer, a stderr
//! console layer, and the debug-string composition seam.
//!
//! # Debug-string deviation
//!
//! A real `OutputDebugStringW` transport needs unsafe FFI, and `sixm-common`
//! forbids unsafe (rule 4), so [`debug_string_layer`] writes to a discarding
//! [`DebugStringWriter`]. The real transport belongs to the `sixm-host`
//! adapter (M1). This layer is the composition seam for `Role::Client` dev
//! (`windows` + `debug_assertions`) builds and discards until then.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing_appender::non_blocking::NonBlocking;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::registry::LookupSpan;

use super::LogSettings;
use crate::paths::{Role, log_dir};

/// Counts failed writes to the wrapped writer, once per failed call.
pub(crate) struct CountingWriter<W: Write> {
    inner: W,
    errors: Arc<AtomicU64>,
}

impl<W: Write> CountingWriter<W> {
    pub(crate) fn new(inner: W, errors: Arc<AtomicU64>) -> Self {
        Self { inner, errors }
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf).inspect_err(|_| {
            self.errors.fetch_add(1, Ordering::Relaxed);
        })
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.inner.write_all(buf).inspect_err(|_| {
            self.errors.fetch_add(1, Ordering::Relaxed);
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush().inspect_err(|_| {
            self.errors.fetch_add(1, Ordering::Relaxed);
        })
    }
}

/// Open `<dir>/<role>-<pid>.<YYYY-MM-DD>.log` via a daily-rolling appender
/// and return the appender plus the file created at build. The pid in the
/// prefix makes the file unique per process.
pub(crate) fn open_file_writer(
    role: Role,
    settings: &LogSettings,
) -> io::Result<(RollingFileAppender, PathBuf)> {
    let dir = settings.dir.clone().unwrap_or_else(|| log_dir(role));
    std::fs::create_dir_all(&dir)?;
    let prefix = format!("{}-{}", role.as_str(), std::process::id());
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(&prefix)
        .filename_suffix("log")
        .build(&dir)
        .map_err(io::Error::other)?;
    let mut newest: Option<(PathBuf, std::time::SystemTime)> = None;
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&format!("{prefix}.")) && name.ends_with(".log") {
            // Pid reuse across days can leave several `<prefix>.*.log` files;
            // the build just created (or rotated) one of them, so keep the
            // newest by modification time.
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if newest.as_ref().is_none_or(|(_, best)| modified >= *best) {
                newest = Some((entry.path(), modified));
            }
        }
    }
    match newest {
        Some((path, _)) => Ok((appender, path)),
        None => Err(io::Error::other("created log file not found")),
    }
}

/// The file layer over a non-blocking handle. ANSI escapes are off: the
/// `ansi` feature is disabled, so formatting is plain text.
pub(crate) fn file_layer<S>(non_blocking: NonBlocking) -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'span> LookupSpan<'span>,
{
    tracing_subscriber::fmt::layer().with_writer(non_blocking)
}

/// The console layer over stderr. Stderr: stdout is
/// reserved for future server console commands. ANSI escapes are off (see
/// [`file_layer`]).
///
/// Known M0-001 limitation: console writes go to blocking stderr on the
/// caller thread; only the file path is lossy/non-blocking. Exposure is
/// limited because per-frame logging is forbidden by observability §2.4; a
/// lossy console is future work.
pub(crate) fn console_layer<S>() -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'span> LookupSpan<'span>,
{
    tracing_subscriber::fmt::layer().with_writer(io::stderr)
}

/// Discarding stand-in for the future `OutputDebugStringW` transport.
/// See the module doc.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DebugStringWriter;

impl Write for DebugStringWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The debug-string composition seam: enabled for `Role::Client` dev builds.
pub(crate) fn debug_string_layer<S>() -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'span> LookupSpan<'span>,
{
    tracing_subscriber::fmt::layer().with_writer(DebugStringWriter::default)
}
