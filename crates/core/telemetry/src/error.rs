//! The one error type of `sixm-telemetry`.

use thiserror::Error;

/// Errors returned by fallible `sixm-telemetry` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed. Writers added by the later M0
    /// issues (crash record, position log) report failures through this
    /// variant instead of failing the host process.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A metric name was registered a second time in the same [`crate::metrics::Registry`].
    #[error("metric already registered: {0}")]
    DuplicateMetric(&'static str),
    /// A histogram was registered with unsorted bounds or more than the
    /// supported number of finite buckets.
    #[error("invalid histogram bounds: {0}")]
    InvalidMetricBounds(&'static str),
    /// A position log does not start with the `SIXMPLOG` magic.
    #[error("position log: bad magic at byte offset {offset}")]
    BadMagic {
        /// Byte offset of the magic field.
        offset: u64,
    },
    /// A position log declares a format version this build does not read.
    #[error(
        "position log: unsupported format version {found} at byte offset {offset}, expected {expected}"
    )]
    UnsupportedFormatVersion {
        /// Version found in the file.
        found: u16,
        /// Version this build reads.
        expected: u16,
        /// Byte offset of the format version field.
        offset: u64,
    },
    /// A position log header carries an invalid field value.
    #[error("position log: invalid header at byte offset {offset}: {reason}")]
    InvalidHeader {
        /// Byte offset of the invalid field.
        offset: u64,
        /// Human-readable reason.
        reason: &'static str,
    },
    /// A position log record carries a kind byte this build does not know.
    #[error("position log: unknown record kind {kind} at byte offset {offset}")]
    UnknownRecordKind {
        /// Unknown record kind byte.
        kind: u8,
        /// Byte offset of the record.
        offset: u64,
    },
    /// An `EVENT` record carries an event code this build does not know.
    #[error("position log: unknown event kind {event} at byte offset {offset}")]
    UnknownEventKind {
        /// Unknown event code.
        event: u8,
        /// Byte offset of the record.
        offset: u64,
    },
    /// A position log ends before the header or a record is complete.
    #[error(
        "position log: truncated at byte offset {offset}: expected {expected} bytes, found {found}"
    )]
    Truncated {
        /// Byte offset where the incomplete part starts.
        offset: u64,
        /// Number of bytes expected at that offset.
        expected: usize,
        /// Number of bytes actually available.
        found: usize,
    },
    /// A log passed to `compare` carries the wrong role.
    #[error("position log: expected {expected} role, found {found}")]
    WrongRole {
        /// Role the caller needed.
        expected: &'static str,
        /// Role the log header declares.
        found: &'static str,
    },
    /// The writer of a log could not write all of it: what is missing cannot be judged.
    #[error("{role} log incomplete: peer {peer} lost {lost} records")]
    Incomplete {
        /// Role the log header declares.
        role: &'static str,
        /// The peer that wrote it.
        peer: u16,
        /// Records that are not in it.
        lost: u32,
    },
}

/// The result type used by fallible `sixm-telemetry` operations.
pub type Result<T> = std::result::Result<T, Error>;
