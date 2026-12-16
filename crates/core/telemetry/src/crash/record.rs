//! The fixed crash-record layout of observability.md §3.4.
//!
//! Line-oriented `key=value`, ASCII, at most 16 KiB. This module has no
//! dependencies on Windows types and allocates nothing on the formatting or
//! writing path: [`format_record`] writes into a caller-supplied buffer and
//! [`RecordHandle`] writes to a pre-opened file. The M1 vectored handler can
//! therefore fill the same [`Fields`] and call [`format_record`] unchanged.
//!
//! Sections and fields whose value is absent (or empty) are omitted, never
//! written with an empty value. The panic extension keys (`aborted`,
//! `message`, `location`) are part of the same layout (§3.6).

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use crate::paths::Role;

/// Maximum size of a formatted crash record: 16 KiB.
pub const RECORD_CAP: usize = 16 * 1024;

/// Client crash-record `phase` values written by the M1 spike
/// (observability.md §4).
pub const PHASE_LOADING: &str = "loading";
/// Client is past `loading`; placeholder for image discovery in the spike.
pub const PHASE_IMAGE_FOUND: &str = "image_found";
/// Client is past `image_found`; placeholder for the game API in the spike.
pub const PHASE_GAME_API_READY: &str = "game_api_ready";
/// Client reached the in-game phase.
pub const PHASE_IN_GAME: &str = "in_game";
/// Client is shutting down cleanly.
pub const PHASE_SHUTTING_DOWN: &str = "shutting_down";

/// The register set of observability.md §3.4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Registers {
    /// General-purpose register `rax`.
    pub rax: u64,
    /// General-purpose register `rbx`.
    pub rbx: u64,
    /// General-purpose register `rcx`.
    pub rcx: u64,
    /// General-purpose register `rdx`.
    pub rdx: u64,
    /// General-purpose register `rsi`.
    pub rsi: u64,
    /// General-purpose register `rdi`.
    pub rdi: u64,
    /// General-purpose register `rbp`.
    pub rbp: u64,
    /// General-purpose register `rsp`.
    pub rsp: u64,
    /// General-purpose register `r8`.
    pub r8: u64,
    /// General-purpose register `r15`.
    pub r15: u64,
    /// Instruction pointer `rip`.
    pub rip: u64,
}

/// The fields of one crash record. Every field is optional so callers fill
/// only what they know; unset fields are omitted from the output.
#[derive(Clone, Debug, Default)]
pub struct Fields<'a> {
    /// Wall-clock time in Unix milliseconds.
    pub time_unix_ms: Option<i64>,
    /// Which binary wrote the record.
    pub role: Option<Role>,
    /// Process id.
    pub pid: Option<u32>,
    /// Build version, written under the §3.4 key `dll_version`.
    pub dll_version: Option<&'a str>,
    /// Git commit, when the build embeds one.
    pub commit: Option<&'a str>,
    /// Host profile (client only).
    pub host_profile: Option<&'a str>,
    /// Game build PE timestamp (client only).
    pub game_build: Option<u64>,
    /// Game image hash (client only).
    pub image_hash: Option<&'a str>,
    /// Lifecycle phase (client only).
    pub phase: Option<&'a str>,
    /// Whether the fault happened inside the loader-lock window.
    pub loader_lock_window: Option<bool>,
    /// Exception code (client vectored handler).
    pub exception: Option<u64>,
    /// Faulting address (client vectored handler).
    pub address: Option<u64>,
    /// Module containing the faulting address.
    pub module: Option<&'a str>,
    /// Module-relative address of the fault.
    pub rva: Option<u64>,
    /// Faulting thread id.
    pub thread: Option<u32>,
    /// Register dump.
    pub registers: Option<Registers>,
    /// Redacted log tail lines.
    pub log_tail: Option<&'a str>,
    /// Last metrics snapshot line.
    pub metrics_tail: Option<&'a str>,
    /// Last position sample line.
    pub position_tail: Option<&'a str>,
    /// Dump outcome and path, e.g. `written path=... bytes=...`.
    pub dump: Option<&'a str>,
    /// Panic message (panic hook).
    pub message: Option<&'a str>,
    /// Panic `file:line` location (panic hook).
    pub location: Option<&'a str>,
    /// `true` when the panic strategy aborts after the hook returns.
    pub aborted: Option<bool>,
}

/// Format `fields` as ASCII `key=value` lines into `out`, returning the
/// number of bytes written. The result never exceeds [`RECORD_CAP`] or
/// `out.len()`. A long log tail is truncated to the available space, keeping
/// its most recent lines.
pub fn format_record(fields: &Fields<'_>, out: &mut [u8]) -> usize {
    let cap = out.len().min(RECORD_CAP);
    let mut sink = BufSink {
        buf: out,
        len: 0,
        cap,
    };

    write_prefix(&mut sink, fields);
    let prefix_len = sink.len();

    if let Some(tail) = non_empty(fields.log_tail) {
        const BEGIN: &[u8] = b"log_tail_begin\n";
        const END: &[u8] = b"log_tail_end\n";

        let mut counter = CountSink::default();
        write_trailing(&mut counter, fields);
        let trailing_len = counter.len;

        let budget = cap
            .saturating_sub(prefix_len)
            .saturating_sub(trailing_len)
            .saturating_sub(BEGIN.len() + END.len());

        if budget > 1 {
            sink.put_bytes(BEGIN);
            write_clipped_tail(&mut sink, tail, budget);
            sink.put_bytes(END);
        }
    }

    write_trailing(&mut sink, fields);
    sink.len()
}

/// A file handle opened before a crash so writing a record performs no path
/// lookup or file creation inside the faulting thread.
#[derive(Debug)]
pub struct RecordHandle {
    file: File,
}

impl RecordHandle {
    /// Create (or truncate) the record file and keep its handle.
    pub fn create(path: &Path) -> io::Result<Self> {
        ensure_parent(path)?;
        File::create(path).map(|file| Self { file })
    }

    /// Wrap an already-open file handle.
    pub fn from_file(file: File) -> Self {
        Self { file }
    }

    /// Write one formatted record through the pre-opened handle.
    pub fn write_record(&mut self, record: &[u8]) -> io::Result<()> {
        self.file.write_all(record)?;
        self.file.flush()
    }
}

/// Create the record file and write one formatted record to it.
///
/// Used by callers that intentionally do not keep a [`RecordHandle`] open.
/// The panic hook and M1 fault handler use [`RecordHandle`] instead.
pub fn write_record_to_path(path: &Path, record: &[u8]) -> io::Result<()> {
    ensure_parent(path)?;
    let mut file = File::create(path)?;
    file.write_all(record)?;
    file.flush()
}

fn ensure_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => fs::create_dir_all(parent),
        _ => Ok(()),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

trait Sink {
    fn put_byte(&mut self, byte: u8);
    fn len(&self) -> usize;

    fn put_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.put_byte(byte);
        }
    }

    fn put_str(&mut self, text: &str) {
        self.put_bytes(text.as_bytes());
    }
}

struct BufSink<'a> {
    buf: &'a mut [u8],
    len: usize,
    cap: usize,
}

impl Sink for BufSink<'_> {
    fn put_byte(&mut self, byte: u8) {
        if self.len < self.cap {
            self.buf[self.len] = byte;
            self.len += 1;
        }
    }

    fn len(&self) -> usize {
        self.len
    }
}

#[derive(Default)]
struct CountSink {
    len: usize,
}

impl Sink for CountSink {
    fn put_byte(&mut self, _byte: u8) {
        self.len += 1;
    }

    fn len(&self) -> usize {
        self.len
    }
}

fn token_prefix<S: Sink>(sink: &mut S, first: &mut bool, key: &str) {
    if !*first {
        sink.put_byte(b' ');
    }
    *first = false;
    sink.put_str(key);
    sink.put_byte(b'=');
}

fn finish_line<S: Sink>(sink: &mut S, first: bool) {
    if !first {
        sink.put_byte(b'\n');
    }
}

fn write_single_escaped<S: Sink>(sink: &mut S, key: &str, value: &str) {
    let mut first = true;
    token_prefix(sink, &mut first, key);
    put_escaped(sink, value);
    finish_line(sink, first);
}

fn put_escaped<S: Sink>(sink: &mut S, text: &str) {
    for ch in text.chars() {
        match ch {
            '\n' => sink.put_str("\\n"),
            '\r' => sink.put_str("\\r"),
            '\t' => sink.put_str("\\t"),
            ' '..='~' => sink.put_byte(ch as u8),
            _ => sink.put_byte(b'?'),
        }
    }
}

fn put_tail_line<S: Sink>(sink: &mut S, line: &str) {
    for ch in line.chars() {
        match ch {
            ' '..='~' => sink.put_byte(ch as u8),
            _ => sink.put_byte(b'?'),
        }
    }
}

fn put_u64_dec<S: Sink>(sink: &mut S, mut value: u64) {
    if value == 0 {
        sink.put_byte(b'0');
        return;
    }
    let mut digits = [0u8; 20];
    let mut count = 0usize;
    while value != 0 {
        digits[count] = b'0' + (value % 10) as u8;
        value /= 10;
        count += 1;
    }
    for index in (0..count).rev() {
        sink.put_byte(digits[index]);
    }
}

fn put_i64_dec<S: Sink>(sink: &mut S, value: i64) {
    if value < 0 {
        sink.put_byte(b'-');
        put_u64_dec(sink, value.unsigned_abs());
    } else {
        put_u64_dec(sink, value as u64);
    }
}

fn put_hex<S: Sink>(sink: &mut S, value: u64, upper: bool, grouped: bool) {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";

    sink.put_str("0x");
    if value == 0 {
        sink.put_byte(b'0');
        return;
    }
    let table = if upper { UPPER } else { LOWER };
    let mut digits = [0u8; 16];
    let mut count = 0usize;
    let mut remaining = value;
    while remaining != 0 {
        digits[count] = table[(remaining & 0xF) as usize];
        remaining >>= 4;
        count += 1;
    }
    for index in 0..count {
        if grouped && index > 0 && (count - index).is_multiple_of(4) {
            sink.put_byte(b'_');
        }
        sink.put_byte(digits[count - 1 - index]);
    }
}

fn write_prefix<S: Sink>(sink: &mut S, fields: &Fields<'_>) {
    if let Some(time) = fields.time_unix_ms {
        let mut first = true;
        token_prefix(sink, &mut first, "time_unix_ms");
        put_i64_dec(sink, time);
        finish_line(sink, first);
    }

    {
        let mut first = true;
        if let Some(role) = fields.role {
            token_prefix(sink, &mut first, "role");
            sink.put_str(role.as_str());
        }
        if let Some(pid) = fields.pid {
            token_prefix(sink, &mut first, "pid");
            put_u64_dec(sink, u64::from(pid));
        }
        if let Some(version) = non_empty(fields.dll_version) {
            token_prefix(sink, &mut first, "dll_version");
            put_escaped(sink, version);
        }
        if let Some(commit) = non_empty(fields.commit) {
            token_prefix(sink, &mut first, "commit");
            put_escaped(sink, commit);
        }
        if let Some(profile) = non_empty(fields.host_profile) {
            token_prefix(sink, &mut first, "host_profile");
            put_escaped(sink, profile);
        }
        finish_line(sink, first);
    }

    {
        let mut first = true;
        if let Some(build) = fields.game_build {
            token_prefix(sink, &mut first, "game_build");
            put_u64_dec(sink, build);
        }
        if let Some(hash) = non_empty(fields.image_hash) {
            token_prefix(sink, &mut first, "image_hash");
            put_escaped(sink, hash);
        }
        if let Some(phase) = non_empty(fields.phase) {
            token_prefix(sink, &mut first, "phase");
            put_escaped(sink, phase);
        }
        if let Some(window) = fields.loader_lock_window {
            token_prefix(sink, &mut first, "loader_lock_window");
            sink.put_byte(if window { b'1' } else { b'0' });
        }
        finish_line(sink, first);
    }

    {
        let mut first = true;
        if let Some(exception) = fields.exception {
            token_prefix(sink, &mut first, "exception");
            put_hex(sink, exception, true, false);
        }
        if let Some(address) = fields.address {
            token_prefix(sink, &mut first, "address");
            put_hex(sink, address, true, true);
        }
        match (non_empty(fields.module), fields.rva) {
            (Some(module), Some(rva)) => {
                token_prefix(sink, &mut first, "module");
                put_escaped(sink, module);
                sink.put_str("+rva=");
                put_hex(sink, rva, false, false);
            }
            (Some(module), None) => {
                token_prefix(sink, &mut first, "module");
                put_escaped(sink, module);
            }
            (None, Some(rva)) => {
                token_prefix(sink, &mut first, "rva");
                put_hex(sink, rva, false, false);
            }
            (None, None) => {}
        }
        if let Some(thread) = fields.thread {
            token_prefix(sink, &mut first, "thread");
            put_u64_dec(sink, u64::from(thread));
        }
        finish_line(sink, first);
    }

    if let Some(registers) = fields.registers {
        let entries: [(&str, u64); 11] = [
            ("rax", registers.rax),
            ("rbx", registers.rbx),
            ("rcx", registers.rcx),
            ("rdx", registers.rdx),
            ("rsi", registers.rsi),
            ("rdi", registers.rdi),
            ("rbp", registers.rbp),
            ("rsp", registers.rsp),
            ("r8", registers.r8),
            ("r15", registers.r15),
            ("rip", registers.rip),
        ];
        let mut first = true;
        for (key, value) in entries {
            token_prefix(sink, &mut first, key);
            put_hex(sink, value, false, false);
        }
        finish_line(sink, first);
    }

    if let Some(aborted) = fields.aborted {
        let mut first = true;
        token_prefix(sink, &mut first, "aborted");
        sink.put_byte(if aborted { b'1' } else { b'0' });
        finish_line(sink, first);
    }
    if let Some(message) = non_empty(fields.message) {
        write_single_escaped(sink, "message", message);
    }
    if let Some(location) = non_empty(fields.location) {
        write_single_escaped(sink, "location", location);
    }
}

fn write_trailing<S: Sink>(sink: &mut S, fields: &Fields<'_>) {
    if let Some(metrics) = non_empty(fields.metrics_tail) {
        write_single_escaped(sink, "metrics_tail", metrics);
    }
    if let Some(position) = non_empty(fields.position_tail) {
        write_single_escaped(sink, "position_tail", position);
    }
    if let Some(dump) = non_empty(fields.dump) {
        write_single_escaped(sink, "dump", dump);
    }
}

fn write_clipped_tail<S: Sink>(sink: &mut S, tail: &str, budget: usize) {
    let total = tail.lines().count();
    if total == 0 || budget == 0 {
        return;
    }

    let mut used = 0usize;
    let mut kept = 0usize;
    for line in tail.lines().rev() {
        let len = line.chars().count() + 1;
        if used + len > budget {
            break;
        }
        used += len;
        kept += 1;
    }

    if kept > 0 {
        for line in tail.lines().skip(total - kept) {
            put_tail_line(sink, line);
            sink.put_byte(b'\n');
        }
        return;
    }

    if budget <= 1 {
        return;
    }
    let Some(last_line) = tail.lines().last() else {
        return;
    };
    let keep_chars = budget - 1;
    let char_count = last_line.chars().count();
    let start_char = char_count.saturating_sub(keep_chars);
    let start_byte = last_line
        .char_indices()
        .nth(start_char)
        .map_or(last_line.len(), |(index, _)| index);
    put_tail_line(sink, &last_line[start_byte..]);
    sink.put_byte(b'\n');
}

#[cfg(test)]
mod tests {
    use super::{
        Fields, PHASE_GAME_API_READY, PHASE_IMAGE_FOUND, PHASE_IN_GAME, PHASE_LOADING,
        PHASE_SHUTTING_DOWN, RECORD_CAP, Registers, format_record,
    };
    use crate::paths::Role;
    use std::collections::BTreeMap;

    fn parse_record(text: &str) -> BTreeMap<String, String> {
        let mut keys = BTreeMap::new();
        let mut in_log_tail = false;
        let mut tail = String::new();
        for line in text.lines() {
            if line == "log_tail_begin" {
                in_log_tail = true;
                continue;
            }
            if line == "log_tail_end" {
                in_log_tail = false;
                keys.insert("log_tail".to_owned(), tail.clone());
                continue;
            }
            if in_log_tail {
                if !tail.is_empty() {
                    tail.push('\n');
                }
                tail.push_str(line);
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let single_value = line.starts_with("message=")
                || line.starts_with("location=")
                || line.starts_with("metrics_tail=")
                || line.starts_with("position_tail=")
                || line.starts_with("dump=");
            if single_value {
                if let Some((key, value)) = line.split_once('=') {
                    keys.insert(key.to_owned(), value.to_owned());
                }
                continue;
            }
            for token in line.split(' ') {
                let Some((key, value)) = token.split_once('=') else {
                    continue;
                };
                if key == "module"
                    && let Some((module, rva)) = value.split_once("+rva=")
                {
                    keys.insert("module".to_owned(), module.to_owned());
                    keys.insert("rva".to_owned(), rva.to_owned());
                    continue;
                }
                keys.insert(key.to_owned(), value.to_owned());
            }
        }
        keys
    }

    #[test]
    fn record_parses_to_documented_keys() {
        let fields = Fields {
            time_unix_ms: Some(1_767_225_600_123),
            role: Some(Role::Server),
            pid: Some(4242),
            dll_version: Some("0.1.0"),
            aborted: Some(false),
            message: Some("panic message"),
            location: Some("src/main.rs:42"),
            ..Fields::default()
        };
        let mut buffer = [0u8; RECORD_CAP];
        let len = format_record(&fields, &mut buffer);
        assert!(len <= RECORD_CAP);
        let text = std::str::from_utf8(&buffer[..len]).expect("record is ASCII");
        assert!(text.is_ascii());
        let keys = parse_record(text);

        let expected = [
            ("time_unix_ms", "1767225600123"),
            ("role", "server"),
            ("pid", "4242"),
            ("dll_version", "0.1.0"),
            ("aborted", "0"),
            ("message", "panic message"),
            ("location", "src/main.rs:42"),
        ];
        for (key, value) in expected {
            assert_eq!(keys.get(key).map(String::as_str), Some(value), "{key}");
        }

        let absent = [
            "commit",
            "host_profile",
            "game_build",
            "image_hash",
            "phase",
            "loader_lock_window",
            "exception",
            "address",
            "module",
            "rva",
            "thread",
            "rax",
            "rbx",
            "rcx",
            "rdx",
            "rsi",
            "rdi",
            "rbp",
            "rsp",
            "r8",
            "r15",
            "rip",
            "log_tail",
            "metrics_tail",
            "position_tail",
            "dump",
        ];
        for key in absent {
            assert!(!keys.contains_key(key), "unexpected key {key}");
        }
        assert!(!text.contains("log_tail_begin"));
        assert!(!text.contains("= "));
        for line in text.lines() {
            assert!(!line.ends_with('='), "empty value in {line}");
        }
        assert_eq!(keys.len(), expected.len());
    }

    #[test]
    fn full_record_formats_every_section_and_omits_empty_ones() {
        let fields = Fields {
            time_unix_ms: Some(1),
            role: Some(Role::Client),
            pid: Some(7),
            dll_version: Some("0.1.0"),
            commit: Some("abc1234"),
            host_profile: Some("larp"),
            game_build: Some(1_794_606_036),
            image_hash: Some("9f2c"),
            phase: Some("in_game"),
            loader_lock_window: Some(false),
            exception: Some(0xC000_0005),
            address: Some(0x7FF6_1A2B_C4D0),
            module: Some("larp-image-3f2c.dll"),
            rva: Some(0x1a2b_c4d0),
            thread: Some(8844),
            registers: Some(Registers {
                rax: 1,
                rip: 0xDEAD_BEEF,
                ..Registers::default()
            }),
            log_tail: Some("line one\nline two\n"),
            metrics_tail: Some("event=\"metrics\""),
            position_tail: Some("tick=1 entity=7:2"),
            dump: Some("written path=dumps/client-7-1.dmp bytes=10"),
            message: None,
            location: None,
            aborted: None,
        };
        let mut buffer = [0u8; RECORD_CAP];
        let len = format_record(&fields, &mut buffer);
        let text = std::str::from_utf8(&buffer[..len]).expect("record is ASCII");
        let keys = parse_record(text);
        assert_eq!(
            keys.get("exception").map(String::as_str),
            Some("0xC0000005")
        );
        assert_eq!(
            keys.get("address").map(String::as_str),
            Some("0x7FF6_1A2B_C4D0")
        );
        assert_eq!(
            keys.get("module").map(String::as_str),
            Some("larp-image-3f2c.dll")
        );
        assert_eq!(keys.get("rva").map(String::as_str), Some("0x1a2bc4d0"));
        assert_eq!(
            keys.get("log_tail").map(String::as_str),
            Some("line one\nline two")
        );
        assert_eq!(
            keys.get("metrics_tail").map(String::as_str),
            Some("event=\"metrics\"")
        );
        assert_eq!(
            keys.get("position_tail").map(String::as_str),
            Some("tick=1 entity=7:2")
        );
        assert!(keys.contains_key("dump"));
        assert!(!keys.contains_key("message"));
        assert!(!keys.contains_key("location"));
        assert!(!keys.contains_key("aborted"));

        let no_tail = Fields {
            log_tail: Some(""),
            metrics_tail: Some(""),
            ..Fields::default()
        };
        let len = format_record(&no_tail, &mut buffer);
        assert_eq!(len, 0);
    }

    #[test]
    fn record_is_capped_at_16_kib() {
        let mut long_tail = String::new();
        for index in 0..4_000 {
            long_tail.push_str("log line ");
            long_tail.push_str(&index.to_string());
            long_tail.push(' ');
            long_tail.push_str(&"x".repeat(80));
            long_tail.push('\n');
        }
        assert!(long_tail.len() > RECORD_CAP * 4);
        let fields = Fields {
            time_unix_ms: Some(1),
            role: Some(Role::Server),
            pid: Some(1),
            log_tail: Some(&long_tail),
            dump: Some("written path=dumps/server-1-1.dmp bytes=1"),
            ..Fields::default()
        };
        let mut buffer = [0u8; RECORD_CAP];
        let len = format_record(&fields, &mut buffer);
        assert!(len <= RECORD_CAP);
        assert!(len > 15 * 1024, "test should exercise the 16 KiB bound");
        let text = std::str::from_utf8(&buffer[..len]).expect("record is ASCII");
        assert!(text.is_ascii());
        assert!(text.contains("log_tail_begin\n"));
        assert!(text.contains("\nlog_tail_end\n"));
        assert!(text.contains("log line 3999 "));
        assert!(!text.contains("log line 0 "));
        assert!(text.contains("dump=written path=dumps/server-1-1.dmp bytes=1"));
    }

    #[test]
    fn client_role_and_phase_values_are_documented_strings() {
        let fields = Fields {
            role: Some(Role::Client),
            phase: Some(PHASE_IN_GAME),
            ..Fields::default()
        };
        let mut buffer = [0u8; RECORD_CAP];
        let len = format_record(&fields, &mut buffer);
        let text = std::str::from_utf8(&buffer[..len]).expect("record is ASCII");
        assert!(text.contains("role=client"));
        assert!(text.contains("phase=in_game"));
        assert_eq!(PHASE_LOADING, "loading");
        assert_eq!(PHASE_IMAGE_FOUND, "image_found");
        assert_eq!(PHASE_GAME_API_READY, "game_api_ready");
        assert_eq!(PHASE_SHUTTING_DOWN, "shutting_down");
    }

    #[test]
    fn abort_marker_is_one_when_aborting() {
        let fields = Fields {
            time_unix_ms: Some(1),
            role: Some(Role::Client),
            pid: Some(1),
            aborted: Some(true),
            ..Fields::default()
        };
        let mut buffer = [0u8; RECORD_CAP];
        let len = format_record(&fields, &mut buffer);
        let text = std::str::from_utf8(&buffer[..len]).expect("record is ASCII");
        assert!(text.contains("aborted=1\n"));
        assert!(!text.contains("aborted=0"));
    }
}
