//! The panic hook of observability.md §3.6.
//!
//! [`install`] writes the same crash-record format as the client crash path
//! with the panic message and location, role, pid, build version and the
//! aborted-versus-unwound marker. It does not write a minidump (ADR-0028);
//! the process keeps its normal panic behaviour through the previous hook.

use std::any::Any;
use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::clock::{Clock, SystemClock};
use crate::paths::{self, Role};

use super::{CrashRecord, unix_seconds_now};

/// Install the crash-record panic hook for `role`.
///
/// Call this as the first statement of `main`, before config and logging.
/// The record storage and file handle are prepared under [`paths::dump_dir`]
/// as `dumps/<role>-<pid>-<start-unix>.txt` before the hook is installed.
/// This leaves an empty record file after a clean run.
pub fn install(role: Role) {
    install_at(role, paths::dump_dir(role));
}

fn install_at(role: Role, dump_dir: PathBuf) {
    let mut record =
        CrashRecord::with_identity(role, dump_dir, std::process::id(), unix_seconds_now());
    let preopen_error = record.preopen().err();
    let record = Mutex::new(record);
    let previous = std::panic::take_hook();
    let hook = move |info: &PanicHookInfo<'_>| {
        let message = panic_message(info.payload());
        let location = info.location().map(|location| {
            let mut formatted = FixedText::<512>::new();
            let _ = write!(formatted, "{}:{}", location.file(), location.line());
            formatted
        });

        let mut record = record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = record.write_panic(
            SystemClock.unix_ms(),
            message,
            location.as_ref().map(FixedText::as_str),
            cfg!(panic = "abort"),
        );

        let mut stderr = std::io::stderr();
        match result {
            Ok(()) => {
                let _ = writeln!(
                    stderr,
                    "sixm: crash record written to {}",
                    record.path().display()
                );
            }
            Err(err) => {
                let _ = writeln!(
                    stderr,
                    "sixm: failed to write crash record to {}: {err}",
                    record.path().display()
                );
            }
        }
        if let Some(err) = &preopen_error {
            let _ = writeln!(stderr, "sixm: crash record could not be pre-opened: {err}");
        }
        drop(record);
        previous(info);
    };
    std::panic::set_hook(Box::new(hook));
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(message) = payload.downcast_ref::<&str>() {
        message
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.as_str()
    } else {
        "non-string panic payload"
    }
}

/// A small stack-allocated UTF-8 string used to format `file:line` without
/// allocating inside the hook.
struct FixedText<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> FixedText<N> {
    const fn new() -> Self {
        Self {
            bytes: [0u8; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for FixedText<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for ch in text.chars() {
            let mut encoded = [0u8; 4];
            let bytes = ch.encode_utf8(&mut encoded).as_bytes();
            if self.len + bytes.len() > N {
                return Err(fmt::Error);
            }
            self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::install_at;
    use crate::paths::Role;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dump_dir() -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sixm-telemetry-panic-hook-{}-{id}",
            std::process::id()
        ))
    }

    #[test]
    fn hook_writes_message_and_location() {
        let dump_dir = temp_dump_dir();
        let _ = fs::remove_dir_all(&dump_dir);
        fs::create_dir_all(&dump_dir).expect("create temp dump dir");
        install_at(Role::Server, dump_dir.clone());

        let prepared_entries: Vec<_> = fs::read_dir(&dump_dir)
            .expect("read prepared dump dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(
            prepared_entries.len(),
            1,
            "hook should pre-create one record"
        );
        assert_eq!(
            fs::metadata(prepared_entries[0].path())
                .expect("metadata for prepared record")
                .len(),
            0,
            "record is empty before a panic"
        );

        let expected_file = file!();
        let result = std::panic::catch_unwind(|| {
            panic!("hook test panic message");
        });
        assert!(result.is_err());

        let entries: Vec<_> = fs::read_dir(&dump_dir)
            .expect("read temp dump dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1, "expected exactly one crash record");
        let path = entries[0].path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("file name");
        let prefix = format!("server-{}-", std::process::id());
        assert!(name.starts_with(&prefix), "{name}");
        assert!(name.ends_with(".txt"), "{name}");
        let stamp = &name[prefix.len()..name.len() - 4];
        assert!(
            !stamp.is_empty() && stamp.chars().all(|c| c.is_ascii_digit()),
            "start-unix must be decimal seconds: {stamp}"
        );

        let content = fs::read_to_string(&path).expect("read crash record");
        drop(std::panic::take_hook());
        let _ = fs::remove_dir_all(&dump_dir);

        assert!(content.is_ascii());
        assert!(content.contains("role=server"));
        assert!(content.contains(&format!("pid={}", std::process::id())));
        assert!(content.contains("dll_version=0.1.0"));
        assert!(content.contains("aborted=0"));
        assert!(!content.contains("aborted=1"));
        assert!(content.contains("message=hook test panic message"));
        let location_prefix = format!("location={expected_file}:");
        let location_line = content
            .lines()
            .find(|line| line.starts_with(&location_prefix))
            .expect("location line");
        let line_number: u32 = location_line[location_prefix.len()..]
            .parse()
            .expect("location line number");
        assert!(line_number > 0);
    }
}
