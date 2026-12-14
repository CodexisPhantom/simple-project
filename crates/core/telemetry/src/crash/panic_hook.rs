//! The panic hook of observability.md §3.6: same record format, the panic
//! message and location, and the aborted-versus-unwound marker.

use std::io;
use std::io::Write as _;
use std::panic;
use std::path::PathBuf;

use super::record;
use crate::clock::{Clock, SystemClock};
use crate::paths::{self, Role};

/// Arm the crash record file for `role` and install the panic hook.
///
/// Never panics: startup must not fail because the record file cannot be
/// opened.
pub fn install(role: Role) {
    let start_unix = SystemClock.unix_ms() / 1000;
    let path = paths::crash_record_path(role, std::process::id(), start_unix);
    let _ = install_at(role, path);
}

/// Open `path`, arm it, and install the hook that writes the record.
pub(crate) fn install_at(role: Role, path: PathBuf) -> io::Result<()> {
    if super::is_armed() {
        return Ok(());
    }
    let file = super::open_record_file(&path)?;
    super::arm(path.clone(), file.clone());
    let prev = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
            *text
        } else if let Some(text) = info.payload().downcast_ref::<String>() {
            text.as_str()
        } else {
            "<non-string panic payload>"
        };
        let mut rec = super::record();
        rec.role = Some(role);
        rec.panic_message = Some(message);
        rec.location = info.location().map(|location| record::Location {
            file: location.file(),
            line: location.line(),
            column: location.column(),
        });
        rec.aborted = Some(cfg!(panic = "abort"));
        let _ = super::write_to(&file, &rec);
        let _ = writeln!(io::stderr(), "crash record written to {}", path.display());
        prev(info);
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Role, install_at};

    #[test]
    fn hook_writes_message_and_location() {
        let dir = std::env::temp_dir().join(format!(
            "sixm-crash-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("server-999-1.txt");
        let prev_hook = std::panic::take_hook();
        install_at(Role::Server, path.clone()).unwrap();

        let result = std::panic::catch_unwind(|| {
            panic!("hook test boom");
        });
        assert!(result.is_err());

        let text = std::fs::read_to_string(&path).expect("crash record exists");
        assert!(text.contains("hook test boom"));
        assert!(text.contains("panic_hook.rs:"));
        if cfg!(panic = "abort") {
            assert!(text.contains("aborted=1"));
        } else {
            assert!(text.contains("aborted=0"));
        }
        assert!(text.contains("role=server"));

        std::panic::set_hook(prev_hook);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
