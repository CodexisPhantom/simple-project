//! Daily log naming, retention sweep and the per-file size safety net
//! (observability.md §2.3, §2.6).
//!
//! Log files are named `<role>-<pid>.<YYYY-MM-DD>.log` in UTC by
//! `tracing_appender`'s daily [`RollingFileAppender`] (`Rotation::DAILY`).
//! [`RollingWriter`] wraps that appender and, as a safety net, splits a file that
//! reaches `max_file_mb` into `.2`, `.3`, ... parts by the same writer. [`sweep`]
//! deletes log files older than `retention_days`, trims the log directory to
//! `max_dir_mb` oldest first, and removes `sessions/<id>` directories whose
//! newest file is older than 30 days; the current file and current session are
//! never deleted.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tracing_appender::rolling::{RollingFileAppender, Rotation};

use super::LogSettings;
use crate::paths::{Role, log_dir};

/// Days a `sessions/<id>` directory is kept after its newest file
/// (observability.md §2.3, §2.6; initial, tuned in M3).
pub const SESSION_RETENTION_DAYS: u64 = 30;

const SECONDS_PER_DAY: u64 = 86_400;
const BYTES_PER_MB: u64 = 1024 * 1024;

/// Counts from one retention sweep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Log files deleted, or that would be deleted in a dry run.
    pub removed_logs: usize,
    /// Bytes of log files deleted, or that would be deleted in a dry run.
    pub removed_bytes: u64,
    /// Session directories deleted, or that would be deleted in a dry run.
    pub removed_sessions: usize,
    /// Files or directories that could not be read or deleted.
    pub failed: usize,
    /// Whether the sweep only reported what it would do.
    pub dry_run: bool,
}

/// Inputs for one retention sweep.
#[derive(Clone, Copy, Debug)]
pub struct SweepOptions<'a> {
    /// `<root>/logs/<role>` directory whose files are swept.
    pub log_dir: &'a Path,
    /// `<root>/sessions` directory; `None` skips session retention.
    pub sessions_dir: Option<&'a Path>,
    /// Log files older than this many days are deleted.
    pub retention_days: u32,
    /// Log directory cap in MiB.
    pub max_dir_mb: u32,
    /// The current process's log file, never deleted.
    pub current_file: Option<&'a Path>,
    /// The current session id, never swept.
    pub current_session: Option<u64>,
    /// Report what would be removed without deleting anything.
    pub dry_run: bool,
}

/// Run one retention sweep and log a single line when it removed something or hit
/// failures. Failures are counted and never returned as an error, so callers
/// such as [`crate::logging::init`] stay non-fatal (observability.md P4 flow 5).
pub fn sweep(options: &SweepOptions<'_>) -> SweepReport {
    let now = SystemTime::now();
    let mut report = SweepReport {
        dry_run: options.dry_run,
        ..SweepReport::default()
    };
    let mut files = collect_log_files(options.log_dir, options.current_file, &mut report);

    // Retention pass: age first, so expired files never count toward the cap.
    let retention =
        Duration::from_secs(u64::from(options.retention_days).saturating_mul(SECONDS_PER_DAY));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in &mut files {
        if entry.is_current || !is_older_than(now, entry.modified, retention) {
            continue;
        }
        if options.dry_run {
            report.removed_logs += 1;
            report.removed_bytes += entry.len;
            entry.present = false;
        } else {
            match fs::remove_file(&entry.path) {
                Ok(()) => {
                    report.removed_logs += 1;
                    report.removed_bytes += entry.len;
                    entry.present = false;
                }
                Err(_) => {
                    report.failed += 1;
                    entry.allow_size = false;
                }
            }
        }
    }

    // Size pass: remove the oldest surviving files until the directory fits.
    let cap = u64::from(options.max_dir_mb).saturating_mul(BYTES_PER_MB);
    let mut total: u64 = files
        .iter()
        .filter(|entry| entry.present)
        .map(|entry| entry.len)
        .sum();
    if total > cap {
        let mut candidates: Vec<&mut LogFile> = files
            .iter_mut()
            .filter(|entry| entry.present && !entry.is_current && entry.allow_size)
            .collect();
        candidates.sort_by(|a, b| {
            a.modified
                .cmp(&b.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        for entry in candidates {
            if total <= cap {
                break;
            }
            let removed = if options.dry_run {
                true
            } else {
                match fs::remove_file(&entry.path) {
                    Ok(()) => true,
                    Err(_) => {
                        report.failed += 1;
                        false
                    }
                }
            };
            if removed {
                total = total.saturating_sub(entry.len);
                report.removed_logs += 1;
                report.removed_bytes += entry.len;
                entry.present = false;
            }
        }
    }

    if let Some(sessions_dir) = options.sessions_dir {
        sweep_sessions(
            sessions_dir,
            options.current_session,
            options.dry_run,
            now,
            &mut report,
        );
    }

    log_sweep(&report);
    report
}

/// Run the retention sweep for `role` using its log settings and the shared
/// session store. `current_file` and `current_session` are never deleted.
pub fn sweep_for_role(
    role: Role,
    settings: &LogSettings,
    current_file: Option<&Path>,
    current_session: Option<u64>,
) -> SweepReport {
    let dir = settings.dir.clone().unwrap_or_else(|| log_dir(role));
    let sessions = sessions_root(role, settings);
    sweep(&SweepOptions {
        log_dir: &dir,
        sessions_dir: sessions.as_deref(),
        retention_days: settings.retention_days,
        max_dir_mb: settings.max_dir_mb,
        current_file,
        current_session,
        dry_run: false,
    })
}

/// The base log file path for this process on the current UTC day.
pub(crate) fn current_log_path(role: Role, settings: &LogSettings) -> PathBuf {
    let dir = settings.dir.clone().unwrap_or_else(|| log_dir(role));
    dir.join(log_file_name(role, std::process::id(), unix_seconds_now()))
}

fn sessions_root(role: Role, settings: &LogSettings) -> Option<PathBuf> {
    if settings.dir.is_none() {
        // session_dir(0) is <root>/sessions/0; its parent is the shared store.
        return crate::paths::session_dir(0).parent().map(Path::to_path_buf);
    }
    let dir = settings.dir.as_deref()?;
    let is_layout = dir.file_name().and_then(|name| name.to_str()) == Some(role.as_str())
        && dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            == Some("logs");
    if is_layout {
        dir.parent()?.parent().map(|root| root.join("sessions"))
    } else {
        None
    }
}

fn is_current_or_part(path: &Path, current: &Path) -> bool {
    if path == current {
        return true;
    }
    if path.parent() != current.parent() {
        return false;
    }
    let (Some(name), Some(current_name)) = (
        path.file_name().and_then(|name| name.to_str()),
        current.file_name().and_then(|name| name.to_str()),
    ) else {
        return false;
    };
    let Some(part) = name
        .strip_prefix(current_name)
        .and_then(|rest| rest.strip_prefix('.'))
    else {
        return false;
    };
    part.parse::<u32>().is_ok_and(|part| part >= 2)
}

struct LogFile {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    is_current: bool,
    present: bool,
    allow_size: bool,
}

fn collect_log_files(
    dir: &Path,
    current_file: Option<&Path>,
    report: &mut SweepReport,
) -> Vec<LogFile> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => {
            report.failed += 1;
            return Vec::new();
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let is_file = match entry.file_type() {
            Ok(file_type) => file_type.is_file(),
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        if !is_file {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let path = entry.path();
        let is_current = current_file.is_some_and(|current| is_current_or_part(&path, current));
        files.push(LogFile {
            path,
            modified,
            len: metadata.len(),
            is_current,
            present: true,
            allow_size: true,
        });
    }
    files
}

fn sweep_sessions(
    sessions_dir: &Path,
    current_session: Option<u64>,
    dry_run: bool,
    now: SystemTime,
    report: &mut SweepReport,
) {
    let entries = match fs::read_dir(sessions_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            report.failed += 1;
            return;
        }
    };
    let mut sessions = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let is_dir = match entry.file_type() {
            Ok(file_type) => file_type.is_dir(),
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        if !is_dir {
            continue;
        }
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u64>().ok())
        else {
            continue;
        };
        if Some(id) == current_session {
            continue;
        }
        sessions.push((id, entry.path()));
    }
    sessions.sort_by_key(|(id, _)| *id);
    let threshold = Duration::from_secs(SESSION_RETENTION_DAYS.saturating_mul(SECONDS_PER_DAY));
    for (_, path) in sessions {
        let newest = match newest_file_time(&path) {
            Ok(newest) => newest,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        if !is_older_than(now, newest, threshold) {
            continue;
        }
        if dry_run {
            report.removed_sessions += 1;
            continue;
        }
        match fs::remove_dir_all(&path) {
            Ok(()) => report.removed_sessions += 1,
            Err(_) => report.failed += 1,
        }
    }
}

fn newest_file_time(path: &Path) -> io::Result<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                let modified = entry.metadata()?.modified()?;
                newest = Some(match newest {
                    Some(current) if current >= modified => current,
                    _ => modified,
                });
            }
        }
    }
    match newest {
        Some(newest) => Ok(newest),
        None => fs::metadata(path)?.modified(),
    }
}

fn is_older_than(now: SystemTime, modified: SystemTime, threshold: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|age| age > threshold)
}

fn log_sweep(report: &SweepReport) {
    if report.failed > 0 {
        tracing::warn!(
            removed_logs = report.removed_logs,
            removed_bytes = report.removed_bytes,
            removed_sessions = report.removed_sessions,
            failed = report.failed,
            dry_run = report.dry_run,
            "log retention sweep completed with failures"
        );
    } else if report.removed_logs > 0 || report.removed_sessions > 0 {
        if report.dry_run {
            tracing::info!(
                removed_logs = report.removed_logs,
                removed_bytes = report.removed_bytes,
                removed_sessions = report.removed_sessions,
                "log retention sweep dry run would remove stale files"
            );
        } else {
            tracing::info!(
                removed_logs = report.removed_logs,
                removed_bytes = report.removed_bytes,
                removed_sessions = report.removed_sessions,
                "log retention sweep removed stale files"
            );
        }
    }
}

/// A writer for one day's log file that splits at `max_file_mb` into `.2`, `.3`
/// parts (observability.md §2.3). The base file is a daily
/// [`RollingFileAppender`] so UTC midnight rotation and naming stay with the
/// appender; only the size cap is handled here. `max_file_mb == 0` disables the
/// cap.
pub(crate) struct RollingWriter {
    dir: PathBuf,
    role: Role,
    pid: u32,
    max_bytes: Option<u64>,
    base: RollingFileAppender,
    overflow: Option<File>,
    part: u32,
    written: u64,
    day: u64,
}

impl RollingWriter {
    pub(crate) fn new(
        role: Role,
        pid: u32,
        dir: PathBuf,
        max_file_mb: u32,
        now_unix: u64,
    ) -> io::Result<Self> {
        let base = rolling_appender(&dir, role, pid)?;
        let base_path = dir.join(log_file_name(role, pid, now_unix));
        let written = fs::metadata(&base_path).map_or(0, |metadata| metadata.len());
        Ok(Self {
            dir,
            role,
            pid,
            max_bytes: (max_file_mb > 0)
                .then_some(u64::from(max_file_mb).saturating_mul(BYTES_PER_MB)),
            base,
            overflow: None,
            part: 1,
            written,
            day: now_unix / SECONDS_PER_DAY,
        })
    }

    fn roll_day_if_needed(&mut self, now_unix: u64) {
        let day = now_unix / SECONDS_PER_DAY;
        if day == self.day {
            return;
        }
        self.day = day;
        self.part = 1;
        self.overflow = None;
        let base_path = self.dir.join(log_file_name(self.role, self.pid, now_unix));
        self.written = fs::metadata(&base_path).map_or(0, |metadata| metadata.len());
    }

    fn advance_part(&mut self, now_unix: u64) -> io::Result<()> {
        self.overflow = None;
        let next = self.part.saturating_add(1);
        let base_name = log_file_name(self.role, self.pid, now_unix);
        let path = self.dir.join(format!("{base_name}.{next}"));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map_or(0, |metadata| metadata.len());
        self.part = next;
        self.written = written;
        self.overflow = Some(file);
        Ok(())
    }
}

impl Write for RollingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let now = unix_seconds_now();
        self.roll_day_if_needed(now);
        while let Some(limit) = self.max_bytes {
            if self.written < limit {
                break;
            }
            self.advance_part(now)?;
        }
        let allowed = match self.max_bytes {
            Some(limit) => {
                usize::try_from((limit - self.written).min(buf.len() as u64)).unwrap_or(buf.len())
            }
            None => buf.len(),
        };
        let slice = &buf[..allowed];
        let written = match self.part {
            1 => self.base.write(slice)?,
            _ => self
                .overflow
                .as_mut()
                .ok_or_else(|| io::Error::other("split log part is not open"))?
                .write(slice)?,
        };
        self.written = self.written.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.base.flush()?;
        if let Some(overflow) = self.overflow.as_mut() {
            overflow.flush()?;
        }
        Ok(())
    }
}

fn rolling_appender(dir: &Path, role: Role, pid: u32) -> io::Result<RollingFileAppender> {
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(format!("{}-{}", role.as_str(), pid))
        .filename_suffix("log")
        .build(dir)
        .map_err(|error| io::Error::other(error.to_string()))
}

/// Open `<dir>/<role>-<pid>.<YYYY-MM-DD>.log` for append, creating the directory
/// if needed, behind a [`RollingWriter`].
pub(crate) fn open_log_file(
    role: Role,
    settings: &LogSettings,
) -> io::Result<(RollingWriter, PathBuf)> {
    let dir = settings.dir.clone().unwrap_or_else(|| log_dir(role));
    fs::create_dir_all(&dir)?;
    let pid = std::process::id();
    let now = unix_seconds_now();
    let path = dir.join(log_file_name(role, pid, now));
    let writer = RollingWriter::new(role, pid, dir, settings.max_file_mb, now)?;
    Ok((writer, path))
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

fn unix_seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn utc_date_from_unix_seconds(unix_secs: u64) -> String {
    let days = (unix_secs / SECONDS_PER_DAY) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A moment for people to read, such as `2026-12-24 09:30 UTC`.
pub fn utc_minute(unix_secs: u64) -> String {
    let date = utc_date_from_unix_seconds(unix_secs);
    let minutes = unix_secs % SECONDS_PER_DAY / 60;
    format!("{date} {:02}:{:02} UTC", minutes / 60, minutes % 60)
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

#[cfg(test)]
mod tests {
    use super::{
        RollingWriter, SECONDS_PER_DAY, SESSION_RETENTION_DAYS, SweepOptions, is_current_or_part,
        log_file_name, open_log_file, sessions_root, sweep, sweep_for_role, unix_seconds_now,
        utc_minute,
    };
    use crate::logging::LogSettings;
    use crate::paths::Role;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const KIB: usize = 1024;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "sixm-rotation-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_aged(path: &Path, bytes: usize, age: Duration) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, vec![b'x'; bytes]).expect("write aged file");
        let file = OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open aged file");
        let modified = SystemTime::now().checked_sub(age).expect("age in range");
        file.set_modified(modified).expect("set mtime");
    }

    fn options<'a>(
        log_dir: &'a Path,
        sessions_dir: Option<&'a Path>,
        current_file: Option<&'a Path>,
        current_session: Option<u64>,
        max_dir_mb: u32,
        dry_run: bool,
    ) -> SweepOptions<'a> {
        SweepOptions {
            log_dir,
            sessions_dir,
            retention_days: 7,
            max_dir_mb,
            current_file,
            current_session,
            dry_run,
        }
    }

    #[test]
    fn a_moment_reads_as_date_and_minute_in_utc() {
        assert_eq!(utc_minute(1_798_104_659), "2026-12-24 09:30 UTC");
        assert_eq!(utc_minute(0), "1970-01-01 00:00 UTC");
    }

    #[test]
    fn file_name_has_role_pid_and_date() {
        let dir = TempDir::new("names");
        let cases = [
            (
                Role::Server,
                4242,
                1_797_249_600,
                "server-4242.2026-12-14.log",
            ),
            (
                Role::Server,
                9001,
                1_797_249_600,
                "server-9001.2026-12-14.log",
            ),
            (Role::Client, 7, 1_709_164_800, "client-7.2024-02-29.log"),
            (Role::Client, 42, 1_709_164_800, "client-42.2024-02-29.log"),
        ];
        for (role, pid, unix_secs, expected) in cases {
            let name = log_file_name(role, pid, unix_secs);
            assert_eq!(name, expected);
            let path = dir.path().join(&name);
            fs::write(&path, b"").expect("create named file");
            assert_eq!(path, dir.path().join(expected));
        }
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .expect("read names dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "client-42.2024-02-29.log",
                "client-7.2024-02-29.log",
                "server-4242.2026-12-14.log",
                "server-9001.2026-12-14.log",
            ]
        );
    }

    #[test]
    fn sweep_deletes_by_age_then_by_size_oldest_first() {
        let dir = TempDir::new("age-size");
        let log_dir = dir.path().join("logs");
        let expired = log_dir.join("expired.log");
        let older_survivor = log_dir.join("older-survivor.log");
        let newer_survivor = log_dir.join("newer-survivor.log");
        let newest = log_dir.join("newest.log");
        write_aged(&expired, 200 * KIB, 10 * DAY);
        write_aged(&older_survivor, 400 * KIB, 3 * DAY);
        write_aged(&newer_survivor, 400 * KIB, 2 * DAY);
        write_aged(&newest, 700 * KIB, 1 * DAY);

        let report = sweep(&options(&log_dir, None, None, None, 1, false));

        assert!(!expired.exists(), "expired file must be removed by age");
        assert!(!older_survivor.exists());
        assert!(!newer_survivor.exists());
        assert!(newest.exists(), "newest survivor must fit the 1 MiB cap");
        assert_eq!(report.removed_logs, 3);
        assert_eq!(report.removed_bytes, (1_000 * KIB) as u64);
        assert_eq!(report.removed_sessions, 0);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn sweep_never_deletes_the_current_file() {
        let dir = TempDir::new("current");
        let log_dir = dir.path().join("logs");
        let current = log_dir.join("server-1.2026-12-14.log");
        write_aged(&current, 1500 * KIB, 10 * DAY);

        let report = sweep(&options(&log_dir, None, Some(&current), None, 1, false));

        assert!(
            current.exists(),
            "current file must survive age and size passes"
        );
        assert_eq!(report.removed_logs, 0);
        assert_eq!(report.removed_bytes, 0);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn sweep_keeps_split_parts_of_the_current_file_above_cap() {
        let dir = TempDir::new("current-parts");
        let log_dir = dir.path().join("logs");
        let current = log_dir.join("server-1.2026-12-14.log");
        let second = log_dir.join("server-1.2026-12-14.log.2");
        write_aged(&current, 600 * KIB, DAY);
        write_aged(&second, 600 * KIB, DAY);

        let report = sweep(&options(&log_dir, None, Some(&current), None, 1, false));

        assert!(current.exists(), "current base file must survive");
        assert!(
            second.exists(),
            "current split part .2 must survive the size pass"
        );
        assert_eq!(report.removed_logs, 0);
        assert_eq!(report.removed_bytes, 0);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn current_part_detection_matches_only_split_parts() {
        let current = Path::new("logs/server-1.2026-12-14.log");
        assert!(is_current_or_part(current, current));
        assert!(is_current_or_part(
            Path::new("logs/server-1.2026-12-14.log.2"),
            current
        ));
        assert!(is_current_or_part(
            Path::new("logs/server-1.2026-12-14.log.10"),
            current
        ));
        assert!(!is_current_or_part(
            Path::new("logs/server-1.2026-12-14.log.1"),
            current
        ));
        assert!(!is_current_or_part(
            Path::new("logs/server-1.2026-12-14.log.2x"),
            current
        ));
        assert!(!is_current_or_part(
            Path::new("other/server-1.2026-12-14.log.2"),
            current
        ));
    }

    #[test]
    fn sessions_root_matches_layout_only() {
        let default = LogSettings::default();
        assert_eq!(
            sessions_root(Role::Server, &default),
            crate::paths::session_dir(0).parent().map(Path::to_path_buf)
        );

        let dir = TempDir::new("sessions-root");
        let layout = LogSettings {
            dir: Some(dir.path().join("logs").join("server")),
            ..LogSettings::default()
        };
        assert_eq!(
            sessions_root(Role::Server, &layout),
            Some(dir.path().join("sessions"))
        );
        assert_eq!(sessions_root(Role::Client, &layout), None);
        let custom = LogSettings {
            dir: Some(dir.path().join("custom")),
            ..LogSettings::default()
        };
        assert_eq!(sessions_root(Role::Server, &custom), None);
    }

    #[test]
    fn sweep_for_role_sweeps_sessions_for_layout_dir() {
        let dir = TempDir::new("sweep-role-layout");
        let log_dir = dir.path().join("logs").join("server");
        fs::create_dir_all(&log_dir).expect("create log dir");
        let stale_log = log_dir.join("expired.log");
        write_aged(&stale_log, 8, 10 * DAY);
        let sessions = dir.path().join("sessions");
        let stale = sessions.join("1");
        let current = sessions.join("2");
        write_aged(&stale.join("old.plog"), 8, 40 * DAY);
        write_aged(&current.join("old.plog"), 8, 40 * DAY);
        let settings = LogSettings {
            dir: Some(log_dir),
            file: true,
            console: false,
            ..LogSettings::default()
        };

        let report = sweep_for_role(Role::Server, &settings, None, Some(2));

        assert!(
            !stale_log.exists(),
            "expired log in layout dir must be removed"
        );
        assert!(
            !stale.exists(),
            "stale session under shared root must be removed"
        );
        assert!(current.exists(), "current session must be kept");
        assert_eq!(report.removed_logs, 1);
        assert_eq!(report.removed_sessions, 1);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn sweep_for_role_ignores_sessions_for_custom_dir() {
        let dir = TempDir::new("sweep-role-custom");
        let log_dir = dir.path().join("custom");
        fs::create_dir_all(&log_dir).expect("create log dir");
        let stale_log = log_dir.join("expired.log");
        write_aged(&stale_log, 8, 10 * DAY);
        let stale_session = dir.path().join("sessions").join("1");
        write_aged(&stale_session.join("old.plog"), 8, 40 * DAY);
        let settings = LogSettings {
            dir: Some(log_dir),
            file: true,
            console: false,
            ..LogSettings::default()
        };

        let report = sweep_for_role(Role::Server, &settings, None, None);

        assert!(!stale_log.exists(), "custom log dir must still be swept");
        assert!(
            stale_session.exists(),
            "non-layout custom dir must not touch sessions"
        );
        assert_eq!(report.removed_logs, 1);
        assert_eq!(report.removed_sessions, 0);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn sweep_deletes_stale_sessions_only() {
        let dir = TempDir::new("sessions");
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(&log_dir).expect("create log dir");
        let sessions = dir.path().join("sessions");
        let stale = sessions.join("1");
        let fresh = sessions.join("2");
        let current = sessions.join("3");
        let mixed = sessions.join("4");
        write_aged(&stale.join("position-server.plog"), 32, 40 * DAY);
        write_aged(&fresh.join("position-server.plog"), 32, 5 * DAY);
        write_aged(&current.join("position-server.plog"), 32, 40 * DAY);
        write_aged(&mixed.join("old.plog"), 32, 40 * DAY);
        write_aged(&mixed.join("newer.plog"), 32, 10 * DAY);

        let report = sweep(&options(
            &log_dir,
            Some(&sessions),
            None,
            Some(3),
            200,
            false,
        ));

        assert!(
            !stale.exists(),
            "session older than 30 days must be removed"
        );
        assert!(fresh.exists(), "session with a recent file must stay");
        assert!(current.exists(), "current session must never be swept");
        assert!(
            mixed.exists(),
            "newest file in mixed session is only 10 days old"
        );
        assert_eq!(report.removed_sessions, 1);
        assert_eq!(report.failed, 0);
        assert_eq!(SESSION_RETENTION_DAYS, 30);
    }

    #[test]
    fn dry_run_reports_without_deleting() {
        let dir = TempDir::new("dry-run");
        let log_dir = dir.path().join("logs");
        let sessions = dir.path().join("sessions");
        let expired = log_dir.join("expired.log");
        let stale_session = sessions.join("9");
        write_aged(&expired, 4 * KIB, 10 * DAY);
        write_aged(&stale_session.join("old.plog"), 8, 40 * DAY);

        let report = sweep(&options(&log_dir, Some(&sessions), None, None, 1, true));

        assert!(expired.exists(), "dry run must keep logs");
        assert!(stale_session.exists(), "dry run must keep sessions");
        assert_eq!(report.removed_logs, 1);
        assert_eq!(report.removed_bytes, (4 * KIB) as u64);
        assert_eq!(report.removed_sessions, 1);
        assert!(report.dry_run);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn roll_day_if_needed_resets_state_on_utc_day_change() {
        let dir = TempDir::new("roll-day-reset");
        let pid = 4242;
        let now = unix_seconds_now();
        let yesterday = now - SECONDS_PER_DAY;
        let yesterday_name = log_file_name(Role::Server, pid, yesterday);
        let yesterday_second = dir.path().join(format!("{yesterday_name}.2"));
        fs::write(&yesterday_second, b"12345").expect("write yesterday second part");
        let mut writer =
            RollingWriter::new(Role::Server, pid, dir.path().to_path_buf(), 1, yesterday)
                .expect("open writer");
        writer
            .advance_part(yesterday)
            .expect("advance yesterday part");
        assert_eq!(writer.part, 2);
        assert!(writer.overflow.is_some());
        assert_eq!(writer.written, 5);

        writer.roll_day_if_needed(now);

        assert_eq!(writer.day, now / SECONDS_PER_DAY);
        assert_eq!(writer.part, 1);
        assert!(writer.overflow.is_none());
        assert_eq!(writer.written, 0);
    }

    #[test]
    fn roll_day_if_needed_reopens_already_full_first_part() {
        let dir = TempDir::new("roll-day-full");
        let pid = 4242;
        let cap = 1024 * KIB;
        let now = unix_seconds_now();
        let yesterday = now - SECONDS_PER_DAY;
        let today_name = log_file_name(Role::Server, pid, now);
        let today_base = dir.path().join(&today_name);
        fs::write(&today_base, vec![b'x'; cap]).expect("write full today file");
        let yesterday_name = log_file_name(Role::Server, pid, yesterday);
        let yesterday_second = dir.path().join(format!("{yesterday_name}.2"));
        fs::write(&yesterday_second, b"old").expect("write yesterday second part");
        let mut writer =
            RollingWriter::new(Role::Server, pid, dir.path().to_path_buf(), 1, yesterday)
                .expect("open writer");
        writer
            .advance_part(yesterday)
            .expect("advance yesterday part");
        assert_eq!(writer.part, 2);
        assert_eq!(writer.written, 3);

        writer.roll_day_if_needed(now);

        assert_eq!(writer.day, now / SECONDS_PER_DAY);
        assert_eq!(writer.part, 1);
        assert!(writer.overflow.is_none());
        assert_eq!(writer.written, cap as u64);

        writer.write_all(b"tail").expect("write after day roll");
        writer.flush().expect("flush after day roll");
        let today_second = dir.path().join(format!("{today_name}.2"));
        assert_eq!(
            fs::metadata(&today_base)
                .expect("first part metadata")
                .len(),
            cap as u64
        );
        assert_eq!(fs::read(&today_second).expect("read second part"), b"tail");
    }

    #[test]
    fn file_at_max_file_mb_is_split_into_second_part() {
        let dir = TempDir::new("split");
        let settings = LogSettings {
            dir: Some(dir.path().to_path_buf()),
            file: true,
            console: false,
            max_file_mb: 1,
            ..LogSettings::default()
        };
        let pid = std::process::id();
        let before = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let (mut writer, first_path) = open_log_file(Role::Server, &settings).expect("open log");
        let after = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let first_name = first_path
            .file_name()
            .expect("first file name")
            .to_string_lossy()
            .into_owned();
        let expected_before = log_file_name(Role::Server, pid, before);
        let expected_after = log_file_name(Role::Server, pid, after);
        assert!(
            first_name == expected_before || first_name == expected_after,
            "unexpected log file name {first_name:?}, expected {expected_before:?} or {expected_after:?}"
        );

        let cap = 1024 * KIB;
        let payload = vec![b'z'; cap * 2 + 123];
        writer.write_all(&payload).expect("write across split");
        writer.flush().expect("flush split writer");

        let second_path = first_path.with_file_name(format!("{first_name}.2"));
        let third_path = first_path.with_file_name(format!("{first_name}.3"));
        assert_eq!(
            fs::metadata(&first_path)
                .expect("first part metadata")
                .len(),
            cap as u64
        );
        assert_eq!(
            fs::metadata(&second_path)
                .expect("second part metadata")
                .len(),
            cap as u64
        );
        assert_eq!(
            fs::metadata(&third_path)
                .expect("third part metadata")
                .len(),
            123
        );
    }
}
