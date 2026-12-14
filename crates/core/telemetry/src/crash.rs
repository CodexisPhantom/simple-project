//! The crash record buffer and the panic hook entry point.
//!
//! [`record`] is the pure §3.4 formatter shared with the M1 vectored
//! handler. [`panic_hook`] installs the hook the other binaries run.
//! The record file is opened once at startup ([`arm`]) into [`OPEN`], and
//! [`write_now`] formats into the prepared [`BUFFER`] and writes it.

pub mod panic_hook;
pub mod record;

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::clock::{Clock, SystemClock};

/// The pre-opened crash record handle, armed once at startup.
static OPEN: OnceLock<(PathBuf, Arc<File>)> = OnceLock::new();

/// The prepared §3.4 buffer: formatting the record allocates nothing.
static BUFFER: Mutex<[u8; record::MAX_BYTES]> = Mutex::new([0; record::MAX_BYTES]);

/// A record prefilled with the fields any caller can fill.
pub fn record() -> record::Record<'static> {
    record::Record {
        time_unix_ms: Some(SystemClock.unix_ms()),
        pid: Some(std::process::id()),
        dll_version: Some(env!("CARGO_PKG_VERSION")),
        commit: option_env!("SIXM_COMMIT"),
        ..Default::default()
    }
}

/// Whether a crash record file is armed.
pub(crate) fn is_armed() -> bool {
    OPEN.get().is_some()
}

/// Create (or truncate) the crash record file and its parent directories.
pub(crate) fn open_record_file(path: &Path) -> io::Result<Arc<File>> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    Ok(Arc::new(file))
}

/// Arm the pre-opened handle. The first call wins; later calls are ignored.
pub(crate) fn arm(path: PathBuf, file: Arc<File>) {
    let _ = OPEN.set((path, file));
}

/// Format `record` into the prepared buffer and write it to the armed file.
///
/// Returns `Ok(0)` when no file is armed.
pub fn write_now(record: &record::Record<'_>) -> io::Result<usize> {
    let Some((_, file)) = OPEN.get() else {
        return Ok(0);
    };
    write_to(file, record)
}

/// Format `record` into the prepared buffer and write it to `file`.
pub(crate) fn write_to(file: &File, record: &record::Record<'_>) -> io::Result<usize> {
    let mut buffer = BUFFER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let len = record.format_into(&mut buffer[..]);
    use std::io::Seek as _;
    use std::io::Write as _;
    file.set_len(0)?;
    let mut target: &File = file;
    target.seek(std::io::SeekFrom::Start(0))?;
    target.write_all(&buffer[..len])?;
    Ok(len)
}
