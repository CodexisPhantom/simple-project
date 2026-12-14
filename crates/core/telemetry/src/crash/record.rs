//! The crash record of observability.md §3.4: line-oriented `key=value`,
//! ASCII, at most 16 KiB, written from a buffer prepared at startup.
//!
//! Keys, in order (each present section only; `None` or an empty string is
//! absent, never `key=` empty):
//!
//! ```text
//! time_unix_ms=<i64>
//! role=<as_str> pid=<u32> dll_version=<str> commit=<str> host_profile=<str>
//! game_build=<u64> image_hash=<str> phase=<str> loader_lock_window=<0|1>
//! exception=0x<HEX> address=0x<HEX> module=<name>+rva=0x<hex> thread=<u32>
//! rax=0x<hex> rbx=... rcx=... rdx=... rsi=... rdi=... rbp=... rsp=...
//! r8=... r9=... r10=... r11=... r12=... r13=... r14=... r15=... rip=...
//! panic_message=<sanitized single line>
//! location=<file>:<line>:<col>
//! aborted=<0|1>
//! log_tail_begin
//! <sanitized lines, '\n' kept, '\r' dropped>
//! log_tail_end
//! metrics_tail=<sanitized single line>
//! position_tail=<sanitized single line>
//! dump=<str> path=<str> bytes=<u64>
//! ```
//!
//! Cap: [`MAX_BYTES`] (16 KiB). [`Record::format_into`] never writes past
//! `out.len()` and returns the bytes written; every line ends with `\n`
//! except possibly a final truncated line. Sanitization keeps printable
//! ASCII (`0x20..=0x7E`); every other byte becomes `'?'` (`log_tail` keeps
//! `'\n'` and drops `'\r'`).
//!
//! Pure formatter: no I/O, no allocation in non-test code, no Windows types,
//! no `unsafe`.

use crate::paths::Role;

/// The documented bound of the crash record (observability.md §3.4).
pub const MAX_BYTES: usize = 16 * 1024;

/// A `file:line:column` panic or fault location.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Location<'a> {
    /// Source file of the panic location.
    pub file: &'a str,
    /// One-based line number.
    pub line: u32,
    /// One-based column number.
    pub column: u32,
}

/// General-purpose registers for the faulting thread (M1 handler fills these).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Registers {
    /// `rax` register, when captured.
    pub rax: Option<u64>,
    /// `rbx` register, when captured.
    pub rbx: Option<u64>,
    /// `rcx` register, when captured.
    pub rcx: Option<u64>,
    /// `rdx` register, when captured.
    pub rdx: Option<u64>,
    /// `rsi` register, when captured.
    pub rsi: Option<u64>,
    /// `rdi` register, when captured.
    pub rdi: Option<u64>,
    /// `rbp` register, when captured.
    pub rbp: Option<u64>,
    /// `rsp` register, when captured.
    pub rsp: Option<u64>,
    /// `r8` register, when captured.
    pub r8: Option<u64>,
    /// `r9` register, when captured.
    pub r9: Option<u64>,
    /// `r10` register, when captured.
    pub r10: Option<u64>,
    /// `r11` register, when captured.
    pub r11: Option<u64>,
    /// `r12` register, when captured.
    pub r12: Option<u64>,
    /// `r13` register, when captured.
    pub r13: Option<u64>,
    /// `r14` register, when captured.
    pub r14: Option<u64>,
    /// `r15` register, when captured.
    pub r15: Option<u64>,
    /// Instruction pointer, when captured.
    pub rip: Option<u64>,
}

/// The crash record fields of observability.md §3.4.
///
/// `None` or an empty string means the section is absent from the output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record<'a> {
    /// Wall-clock Unix time in milliseconds.
    pub time_unix_ms: Option<i64>,
    /// Which binary wrote the record.
    pub role: Option<Role>,
    /// Process id.
    pub pid: Option<u32>,
    /// Crate version (`CARGO_PKG_VERSION`).
    pub dll_version: Option<&'a str>,
    /// Build commit (`SIXM_COMMIT`), when set.
    pub commit: Option<&'a str>,
    /// Host profile label, when known.
    pub host_profile: Option<&'a str>,
    /// Game build id, when known.
    pub game_build: Option<u64>,
    /// Game image hash, when known.
    pub image_hash: Option<&'a str>,
    /// Lifecycle phase, when known.
    pub phase: Option<&'a str>,
    /// Whether the fault hit inside the loader-lock window.
    pub loader_lock_window: Option<bool>,
    /// Windows exception code, when known.
    pub exception: Option<u32>,
    /// Fault address, when known.
    pub address: Option<u64>,
    /// Owning module name and rva, when known.
    pub module_rva: Option<(&'a str, u64)>,
    /// Faulting thread id, when known.
    pub thread: Option<u32>,
    /// Captured registers, when known.
    pub registers: Option<Registers>,
    /// Panic message (M0 panic-hook path).
    pub panic_message: Option<&'a str>,
    /// Panic location (M0 panic-hook path).
    pub location: Option<Location<'a>>,
    /// True when the process aborts instead of unwinding.
    pub aborted: Option<bool>,
    /// Last log lines (M1/M0-008 fill this; may contain newlines).
    pub log_tail: Option<&'a str>,
    /// Last metrics line (M1 fills this; single line).
    pub metrics_tail: Option<&'a str>,
    /// Last position sample (M3 fills this; single line).
    pub position_tail: Option<&'a str>,
    /// Dump outcome (`written`, `skipped_*`, `failed:*`).
    pub dump: Option<&'a str>,
    /// Dump file path, when a dump was written.
    pub dump_path: Option<&'a str>,
    /// Dump file size in bytes, when a dump was written.
    pub dump_bytes: Option<u64>,
}

impl Record<'_> {
    /// Format the record into `out`, returning the bytes written.
    ///
    /// Never writes past `out.len()`. Each present section is written in the
    /// documented key order; absent sections are omitted.
    pub fn format_into(&self, out: &mut [u8]) -> usize {
        let mut cursor = Cursor { buf: out, pos: 0 };
        if let Some(time) = self.time_unix_ms {
            cursor.push_str("time_unix_ms=");
            cursor.push_i64(time);
            cursor.push_byte(b'\n');
        }
        {
            let mut line = LineWriter::new();
            if let Some(role) = self.role {
                line.field(&mut cursor, "role=", role.as_str());
            }
            if let Some(pid) = self.pid {
                line.field_u32(&mut cursor, "pid=", pid);
            }
            if let Some(value) = non_empty(self.dll_version) {
                line.field(&mut cursor, "dll_version=", value);
            }
            if let Some(value) = non_empty(self.commit) {
                line.field(&mut cursor, "commit=", value);
            }
            if let Some(value) = non_empty(self.host_profile) {
                line.field(&mut cursor, "host_profile=", value);
            }
            line.end(&mut cursor);
        }
        {
            let mut line = LineWriter::new();
            if let Some(value) = self.game_build {
                line.field_u64(&mut cursor, "game_build=", value);
            }
            if let Some(value) = non_empty(self.image_hash) {
                line.field(&mut cursor, "image_hash=", value);
            }
            if let Some(value) = non_empty(self.phase) {
                line.field(&mut cursor, "phase=", value);
            }
            if let Some(value) = self.loader_lock_window {
                line.flag(&mut cursor, "loader_lock_window=", value);
            }
            line.end(&mut cursor);
        }
        {
            let mut line = LineWriter::new();
            if let Some(value) = self.exception {
                line.field_hex_upper(&mut cursor, "exception=", u64::from(value));
            }
            if let Some(value) = self.address {
                line.field_hex_upper(&mut cursor, "address=", value);
            }
            if let Some((name, rva)) = self.module_rva
                && !name.is_empty()
            {
                line.space(&mut cursor);
                cursor.push_str("module=");
                cursor.push_sanitized(name);
                cursor.push_str("+rva=0x");
                cursor.push_hex_lower(rva);
            }
            if let Some(value) = self.thread {
                line.field_u32(&mut cursor, "thread=", value);
            }
            line.end(&mut cursor);
        }
        if let Some(registers) = self.registers.as_ref()
            && registers.any()
        {
            let mut line = LineWriter::new();
            registers.write_fields(&mut cursor, &mut line);
            line.end(&mut cursor);
        }
        if let Some(value) = non_empty(self.panic_message) {
            cursor.push_str("panic_message=");
            cursor.push_sanitized(value);
            cursor.push_byte(b'\n');
        }
        if let Some(location) = self.location.as_ref() {
            cursor.push_str("location=");
            cursor.push_sanitized(location.file);
            cursor.push_byte(b':');
            cursor.push_u32(location.line);
            cursor.push_byte(b':');
            cursor.push_u32(location.column);
            cursor.push_byte(b'\n');
        }
        if let Some(value) = self.aborted {
            cursor.push_str("aborted=");
            cursor.push_byte(if value { b'1' } else { b'0' });
            cursor.push_byte(b'\n');
        }
        if let Some(value) = non_empty(self.log_tail) {
            cursor.push_str("log_tail_begin\n");
            cursor.push_log_tail(value);
            if !cursor.ends_with_newline() {
                cursor.push_byte(b'\n');
            }
            cursor.push_str("log_tail_end\n");
        }
        if let Some(value) = non_empty(self.metrics_tail) {
            cursor.push_str("metrics_tail=");
            cursor.push_sanitized(value);
            cursor.push_byte(b'\n');
        }
        if let Some(value) = non_empty(self.position_tail) {
            cursor.push_str("position_tail=");
            cursor.push_sanitized(value);
            cursor.push_byte(b'\n');
        }
        {
            let mut line = LineWriter::new();
            if let Some(value) = non_empty(self.dump) {
                line.field(&mut cursor, "dump=", value);
            }
            if let Some(value) = non_empty(self.dump_path) {
                line.field(&mut cursor, "path=", value);
            }
            if let Some(value) = self.dump_bytes {
                line.field_u64(&mut cursor, "bytes=", value);
            }
            line.end(&mut cursor);
        }
        cursor.pos
    }
}

impl Registers {
    /// Whether at least one register was captured.
    fn any(&self) -> bool {
        self.rax.is_some()
            || self.rbx.is_some()
            || self.rcx.is_some()
            || self.rdx.is_some()
            || self.rsi.is_some()
            || self.rdi.is_some()
            || self.rbp.is_some()
            || self.rsp.is_some()
            || self.r8.is_some()
            || self.r9.is_some()
            || self.r10.is_some()
            || self.r11.is_some()
            || self.r12.is_some()
            || self.r13.is_some()
            || self.r14.is_some()
            || self.r15.is_some()
            || self.rip.is_some()
    }

    /// Write the present registers in struct order.
    fn write_fields(&self, cursor: &mut Cursor<'_>, line: &mut LineWriter) {
        let fields: [(&str, Option<u64>); 17] = [
            ("rax=", self.rax),
            ("rbx=", self.rbx),
            ("rcx=", self.rcx),
            ("rdx=", self.rdx),
            ("rsi=", self.rsi),
            ("rdi=", self.rdi),
            ("rbp=", self.rbp),
            ("rsp=", self.rsp),
            ("r8=", self.r8),
            ("r9=", self.r9),
            ("r10=", self.r10),
            ("r11=", self.r11),
            ("r12=", self.r12),
            ("r13=", self.r13),
            ("r14=", self.r14),
            ("r15=", self.r15),
            ("rip=", self.rip),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                line.space(cursor);
                cursor.push_str(key);
                cursor.push_str("0x");
                cursor.push_hex_lower(value);
            }
        }
    }
}

/// Returns the string unless it is `None` or empty.
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

/// Write cursor over `&mut [u8]` that truncates instead of growing.
struct Cursor<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn push_byte(&mut self, byte: u8) {
        if self.pos < self.buf.len() {
            self.buf[self.pos] = byte;
            self.pos += 1;
        }
    }

    fn push_str(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let room = self.buf.len().saturating_sub(self.pos);
        let take = bytes.len().min(room);
        self.buf[self.pos..self.pos + take].copy_from_slice(&bytes[..take]);
        self.pos += take;
    }

    /// Copy printable ASCII; every other byte becomes `'?'`.
    fn push_sanitized(&mut self, text: &str) {
        for byte in text.bytes() {
            if matches!(byte, 0x20..=0x7E) {
                self.push_byte(byte);
            } else {
                self.push_byte(b'?');
            }
        }
    }

    /// Copy the log tail: keep `'\n'`, drop `'\r'`, sanitize the rest.
    fn push_log_tail(&mut self, text: &str) {
        for byte in text.bytes() {
            if byte == b'\n' {
                self.push_byte(byte);
            } else if byte == b'\r' {
                continue;
            } else if matches!(byte, 0x20..=0x7E) {
                self.push_byte(byte);
            } else {
                self.push_byte(b'?');
            }
        }
    }

    fn push_u32(&mut self, mut value: u32) {
        let mut digits = [0u8; 10];
        let mut len = 0;
        loop {
            digits[len] = b'0' + (value % 10) as u8;
            len += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for digit in digits[..len].iter().rev() {
            self.push_byte(*digit);
        }
    }

    fn push_u64(&mut self, mut value: u64) {
        let mut digits = [0u8; 20];
        let mut len = 0;
        loop {
            digits[len] = b'0' + (value % 10) as u8;
            len += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for digit in digits[..len].iter().rev() {
            self.push_byte(*digit);
        }
    }

    fn push_i64(&mut self, value: i64) {
        if value < 0 {
            self.push_byte(b'-');
            // `unsigned_abs` avoids overflow on `i64::MIN`.
            self.push_u64(value.unsigned_abs());
        } else {
            self.push_u64(value as u64);
        }
    }

    fn push_hex_lower(&mut self, mut value: u64) {
        if value == 0 {
            self.push_byte(b'0');
            return;
        }
        let mut digits = [0u8; 16];
        let mut len = 0;
        while value > 0 {
            let nibble = (value & 0xF) as u8;
            digits[len] = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
            len += 1;
            value >>= 4;
        }
        for digit in digits[..len].iter().rev() {
            self.push_byte(*digit);
        }
    }

    fn push_hex_upper(&mut self, mut value: u64) {
        if value == 0 {
            self.push_byte(b'0');
            return;
        }
        let mut digits = [0u8; 16];
        let mut len = 0;
        while value > 0 {
            let nibble = (value & 0xF) as u8;
            digits[len] = if nibble < 10 {
                b'0' + nibble
            } else {
                b'A' + (nibble - 10)
            };
            len += 1;
            value >>= 4;
        }
        for digit in digits[..len].iter().rev() {
            self.push_byte(*digit);
        }
    }

    fn ends_with_newline(&self) -> bool {
        self.pos > 0 && self.buf[self.pos - 1] == b'\n'
    }
}

/// Tracks whether a space-joined line already has a field.
struct LineWriter {
    started: bool,
}

impl LineWriter {
    fn new() -> Self {
        Self { started: false }
    }

    fn space(&mut self, cursor: &mut Cursor<'_>) {
        if self.started {
            cursor.push_byte(b' ');
        }
        self.started = true;
    }

    fn field(&mut self, cursor: &mut Cursor<'_>, key: &str, value: &str) {
        self.space(cursor);
        cursor.push_str(key);
        cursor.push_sanitized(value);
    }

    fn field_u32(&mut self, cursor: &mut Cursor<'_>, key: &str, value: u32) {
        self.space(cursor);
        cursor.push_str(key);
        cursor.push_u32(value);
    }

    fn field_u64(&mut self, cursor: &mut Cursor<'_>, key: &str, value: u64) {
        self.space(cursor);
        cursor.push_str(key);
        cursor.push_u64(value);
    }

    fn field_hex_upper(&mut self, cursor: &mut Cursor<'_>, key: &str, value: u64) {
        self.space(cursor);
        cursor.push_str(key);
        cursor.push_str("0x");
        cursor.push_hex_upper(value);
    }

    fn flag(&mut self, cursor: &mut Cursor<'_>, key: &str, value: bool) {
        self.space(cursor);
        cursor.push_str(key);
        cursor.push_byte(if value { b'1' } else { b'0' });
    }

    /// End the line when at least one field was written.
    fn end(&self, cursor: &mut Cursor<'_>) {
        if self.started {
            cursor.push_byte(b'\n');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Location, MAX_BYTES, Record};
    use crate::paths::Role;

    /// Parse `key=value` tokens from one line of the record.
    fn tokens(line: &str) -> Vec<(&str, &str)> {
        line.split(' ')
            .filter_map(|part| part.split_once('='))
            .collect()
    }

    #[test]
    fn record_parses_to_documented_keys() {
        let record = Record {
            time_unix_ms: Some(1_767_225_600_123),
            role: Some(Role::Server),
            pid: Some(15152),
            dll_version: Some("0.1.0"),
            commit: Some("7434e5c"),
            panic_message: Some("boom happened"),
            location: Some(Location {
                file: "src/main.rs",
                line: 42,
                column: 7,
            }),
            aborted: Some(false),
            ..Default::default()
        };
        let mut out = [0u8; MAX_BYTES];
        let len = record.format_into(&mut out);
        let text = core::str::from_utf8(&out[..len]).expect("record is ASCII");

        let mut seen: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("panic_message=") {
                seen.insert("panic_message", value);
                continue;
            }
            for (key, value) in tokens(line) {
                seen.insert(key, value);
            }
        }
        assert_eq!(seen.get("time_unix_ms"), Some(&"1767225600123"));
        assert_eq!(seen.get("role"), Some(&"server"));
        assert_eq!(seen.get("pid"), Some(&"15152"));
        assert_eq!(seen.get("dll_version"), Some(&"0.1.0"));
        assert_eq!(seen.get("commit"), Some(&"7434e5c"));
        assert_eq!(seen.get("panic_message"), Some(&"boom happened"));
        assert_eq!(seen.get("location"), Some(&"src/main.rs:42:7"));
        assert_eq!(seen.get("aborted"), Some(&"0"));

        for absent in [
            "exception",
            "address",
            "module",
            "thread",
            "rax",
            "host_profile",
            "game_build",
            "image_hash",
            "phase",
            "loader_lock_window",
            "log_tail_begin",
            "metrics_tail",
            "position_tail",
            "dump",
        ] {
            assert!(!seen.contains_key(absent), "key {absent} must be absent");
            assert!(!text.contains(absent), "output must not mention {absent}");
        }
    }

    #[test]
    fn record_is_capped_at_16_kib() {
        let chunk = "tail line 0123456789 abcdefghijklmnopqrstuvwxyz\n";
        let log_tail: String = chunk.repeat(2048);
        assert!(log_tail.len() > 64 * 1024);
        let record = Record {
            time_unix_ms: Some(1_767_225_600_123),
            log_tail: Some(log_tail.as_str()),
            ..Default::default()
        };
        let mut out = [0u8; MAX_BYTES];
        let len = record.format_into(&mut out);
        assert!(len <= MAX_BYTES);
        let text = core::str::from_utf8(&out[..len]).expect("record is ASCII");
        assert!(text.starts_with("time_unix_ms=1767225600123\n"));
        assert!(text.is_ascii());

        // The full tail cannot fit: formatting into an unbounded-feeling
        // buffer of exactly MAX_BYTES fills it completely.
        assert_eq!(len, MAX_BYTES);

        let mut tiny = [0u8; 16];
        assert_eq!(record.format_into(&mut tiny), 16);
    }

    #[test]
    fn abort_marker_is_one_when_aborting() {
        let record = Record {
            aborted: Some(true),
            ..Default::default()
        };
        let mut out = [0u8; MAX_BYTES];
        let len = record.format_into(&mut out);
        let text = core::str::from_utf8(&out[..len]).expect("record is ASCII");
        assert!(text.contains("aborted=1"));
        assert!(!text.contains("aborted=0"));
    }
}
