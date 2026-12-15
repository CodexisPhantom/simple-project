//! The crash record and the panic hook (observability.md §3.4 and §3.6).
//!
//! A [`CrashRecord`] owns a preallocated 16 KiB output buffer and the fields
//! any caller can fill. [`CrashRecord::record`] returns an accessor with one
//! setter per field; [`CrashRecord::write_now`] formats the record through
//! [`record::format_record`] and writes it once. The formatter itself lives in
//! [`record`], contains no Windows types and allocates nothing, so the M1
//! vectored handler can fill its own fields and call it unchanged.
//!
//! [`panic_hook`] installs the panic hook used by the server, bot, launcher
//! and services binaries. It fills the panic message, location, role, pid,
//! build version and abort marker, and writes the same record format.

pub mod panic_hook;
pub mod record;

use std::path::{Path, PathBuf};

use crate::clock::{Clock, SystemClock};
use crate::error::Result;
use crate::paths::{self, Role};

pub use panic_hook::install;
pub use record::Registers;

/// Maximum size of a crash record on disk: 16 KiB (observability.md §3.4).
pub const RECORD_CAP: usize = record::RECORD_CAP;

/// The crash-record buffer: fixed field values plus the preallocated text
/// buffer they are formatted into.
///
/// Construction captures the role, pid and process start time used in the
/// `dumps/<role>-<pid>-<start-unix>.txt` file name. The buffer is reused on
/// every write; formatting and writing allocate nothing once the field
/// values are prepared. Call [`CrashRecord::preopen`] at startup to keep a
/// handle to the record file open before a crash; the panic hook uses this
/// path so its write does not create a file or allocate record storage.
pub struct CrashRecord {
    role: Role,
    dump_dir: PathBuf,
    start_unix: u64,
    fields: OwnedFields,
    path: PathBuf,
    handle: Option<record::RecordHandle>,
    buffer: [u8; RECORD_CAP],
}

impl CrashRecord {
    /// Prepare a record for `role` using the standard [`paths::dump_dir`] and
    /// the current process id and Unix start time.
    pub fn new(role: Role) -> Self {
        let dump_dir = paths::dump_dir(role);
        let pid = std::process::id();
        let start_unix = unix_seconds_now();
        Self::with_identity(role, dump_dir, pid, start_unix)
    }

    /// Prepare a record in an explicit dump directory, for callers that
    /// override [`paths::dump_dir`] (tests and the panic hook's test seam).
    pub fn at(role: Role, dump_dir: impl Into<PathBuf>) -> Self {
        let pid = std::process::id();
        let start_unix = unix_seconds_now();
        Self::with_identity(role, dump_dir.into(), pid, start_unix)
    }

    pub(crate) fn with_identity(role: Role, dump_dir: PathBuf, pid: u32, start_unix: u64) -> Self {
        let fields = OwnedFields {
            role: Some(role),
            pid: Some(pid),
            dll_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            ..OwnedFields::default()
        };
        let path = record_path(&dump_dir, role, pid, start_unix);
        Self {
            role,
            dump_dir,
            start_unix,
            fields,
            path,
            handle: None,
            buffer: [0u8; RECORD_CAP],
        }
    }

    /// The path this record writes to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Open the record file at startup and keep the handle for [`Self::write_now`].
    ///
    /// This creates the file, so an empty record remains if the process exits
    /// cleanly. Preparing the file before a panic avoids path-based creation in
    /// the hook.
    pub fn preopen(&mut self) -> Result<()> {
        self.handle = Some(record::RecordHandle::create(&self.path)?);
        Ok(())
    }

    /// Accessors for every field a caller can fill. Unset fields (and empty
    /// strings) are omitted from the record instead of written empty.
    pub fn record(&mut self) -> RecordAccessor<'_> {
        RecordAccessor { record: self }
    }

    /// Format the fields into the preallocated buffer and write the record to
    /// the pre-opened handle, or create the file at [`Self::path`] when no
    /// handle was opened.
    pub fn write_now(&mut self) -> Result<()> {
        let fields = self.fields.view();
        write_fields(&fields, &mut self.buffer, &self.path, self.handle.as_mut())
    }

    /// Fill panic-specific fields by borrowing the panic data, then write using
    /// the storage prepared before the hook was installed. No field strings or
    /// record storage are allocated here; long messages are truncated by the
    /// fixed-capacity formatter.
    pub(crate) fn write_panic(
        &mut self,
        time_unix_ms: i64,
        message: &str,
        location: Option<&str>,
        aborted: bool,
    ) -> Result<()> {
        let fields = record::Fields {
            time_unix_ms: Some(time_unix_ms),
            message: Some(message),
            location,
            aborted: Some(aborted),
            ..self.fields.view()
        };
        write_fields(&fields, &mut self.buffer, &self.path, self.handle.as_mut())
    }

    fn refresh_path(&mut self) {
        let role = self.fields.role.unwrap_or(self.role);
        let pid = self.fields.pid.unwrap_or_else(std::process::id);
        self.path = record_path(&self.dump_dir, role, pid, self.start_unix);
        // A handle opened for the old identity must not receive the new path's record.
        self.handle = None;
    }
}

/// Field accessors returned by [`CrashRecord::record`].
pub struct RecordAccessor<'a> {
    record: &'a mut CrashRecord,
}

macro_rules! text_setters {
    ($($name:ident),* $(,)?) => {
        $(
            #[doc = concat!("Set the `", stringify!($name), "` field.")]
            pub fn $name(&mut self, value: &str) -> &mut Self {
                self.record.fields.$name = Some(value.to_owned());
                self
            }
        )*
    };
}

macro_rules! value_setters {
    ($($name:ident: $ty:ty),* $(,)?) => {
        $(
            #[doc = concat!("Set the `", stringify!($name), "` field.")]
            pub fn $name(&mut self, value: $ty) -> &mut Self {
                self.record.fields.$name = Some(value);
                self
            }
        )*
    };
}

impl RecordAccessor<'_> {
    /// Set `time_unix_ms`.
    pub fn time_unix_ms(&mut self, value: i64) -> &mut Self {
        self.record.fields.time_unix_ms = Some(value);
        self
    }

    /// Set `role` and update the record path when its identity changes.
    /// A changed identity invalidates any pre-opened handle; call
    /// [`CrashRecord::preopen`] again before writing if a pre-opened handle is
    /// required.
    pub fn role(&mut self, role: Role) -> &mut Self {
        if self.record.fields.role != Some(role) {
            self.record.fields.role = Some(role);
            self.record.refresh_path();
        }
        self
    }

    /// Set `pid` and update the record path when its identity changes. A
    /// changed identity invalidates any pre-opened handle; call
    /// [`CrashRecord::preopen`] again before writing if a pre-opened handle is
    /// required.
    pub fn pid(&mut self, pid: u32) -> &mut Self {
        if self.record.fields.pid != Some(pid) {
            self.record.fields.pid = Some(pid);
            self.record.refresh_path();
        }
        self
    }

    text_setters!(
        dll_version,
        commit,
        host_profile,
        image_hash,
        phase,
        module,
        log_tail,
        metrics_tail,
        position_tail,
        dump,
        message,
        location,
    );

    value_setters!(
        game_build: u64,
        loader_lock_window: bool,
        exception: u64,
        address: u64,
        rva: u64,
        thread: u32,
        registers: Registers,
        aborted: bool,
    );
}

#[derive(Default)]
struct OwnedFields {
    time_unix_ms: Option<i64>,
    role: Option<Role>,
    pid: Option<u32>,
    dll_version: Option<String>,
    commit: Option<String>,
    host_profile: Option<String>,
    game_build: Option<u64>,
    image_hash: Option<String>,
    phase: Option<String>,
    loader_lock_window: Option<bool>,
    exception: Option<u64>,
    address: Option<u64>,
    module: Option<String>,
    rva: Option<u64>,
    thread: Option<u32>,
    registers: Option<Registers>,
    log_tail: Option<String>,
    metrics_tail: Option<String>,
    position_tail: Option<String>,
    dump: Option<String>,
    message: Option<String>,
    location: Option<String>,
    aborted: Option<bool>,
}

impl OwnedFields {
    fn view(&self) -> record::Fields<'_> {
        record::Fields {
            time_unix_ms: self.time_unix_ms,
            role: self.role,
            pid: self.pid,
            dll_version: self.dll_version.as_deref(),
            commit: self.commit.as_deref(),
            host_profile: self.host_profile.as_deref(),
            game_build: self.game_build,
            image_hash: self.image_hash.as_deref(),
            phase: self.phase.as_deref(),
            loader_lock_window: self.loader_lock_window,
            exception: self.exception,
            address: self.address,
            module: self.module.as_deref(),
            rva: self.rva,
            thread: self.thread,
            registers: self.registers,
            log_tail: self.log_tail.as_deref(),
            metrics_tail: self.metrics_tail.as_deref(),
            position_tail: self.position_tail.as_deref(),
            dump: self.dump.as_deref(),
            message: self.message.as_deref(),
            location: self.location.as_deref(),
            aborted: self.aborted,
        }
    }
}

fn write_fields(
    fields: &record::Fields<'_>,
    buffer: &mut [u8; RECORD_CAP],
    path: &Path,
    handle: Option<&mut record::RecordHandle>,
) -> Result<()> {
    let len = record::format_record(fields, buffer);
    let bytes = &buffer[..len];
    match handle {
        Some(handle) => handle.write_record(bytes)?,
        None => record::write_record_to_path(path, bytes)?,
    }
    Ok(())
}

fn record_path(dump_dir: &Path, role: Role, pid: u32, start_unix: u64) -> PathBuf {
    dump_dir.join(paths::dump_file_name(role, pid, start_unix, "txt"))
}

pub(crate) fn unix_seconds_now() -> u64 {
    u64::try_from(SystemClock.unix_ms() / 1_000).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{CrashRecord, RECORD_CAP};
    use crate::paths::Role;
    use std::fs;
    use std::path::Path;

    #[test]
    fn record_path_uses_role_pid_and_start_naming() {
        let record = CrashRecord::with_identity(
            Role::Server,
            Path::new("root").join("dumps"),
            123,
            1_767_225_600,
        );
        assert_eq!(
            record.path(),
            Path::new("root")
                .join("dumps")
                .join("server-123-1767225600.txt")
        );
    }

    #[test]
    fn setting_unchanged_identity_preserves_preopened_handle() {
        let dump_dir = std::env::temp_dir().join(format!(
            "sixm-telemetry-preopened-record-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dump_dir);
        fs::create_dir_all(&dump_dir).expect("create temp dump dir");
        let mut record = CrashRecord::with_identity(Role::Server, dump_dir.clone(), 123, 456);
        record.preopen().expect("preopen crash record");

        {
            let mut fields = record.record();
            fields.role(Role::Server).pid(123);
        }
        assert!(
            record.handle.is_some(),
            "same identity must keep its handle"
        );
        record.write_now().expect("write through pre-opened handle");

        let content = fs::read_to_string(record.path()).expect("read crash record");
        assert!(content.contains("role=server"));
        assert!(content.contains("pid=123"));
        drop(record);
        let _ = fs::remove_dir_all(&dump_dir);
    }

    #[test]
    fn record_buffer_is_16_kib() {
        assert_eq!(RECORD_CAP, 16 * 1024);
    }
}
