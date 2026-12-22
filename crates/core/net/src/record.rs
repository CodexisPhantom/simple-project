//! The netcode recording: what crossed the transport seam, in order (observability.md §7).
//!
//! [`Recording`] owns the file and its writer thread. The transport holds a [`RecordHandle`] and
//! copies every datagram and stream message into a bounded ring; it never touches the file and
//! never waits. Payloads are recorded after QUIC decryption, so a capture needs no keys, and it
//! holds other players' data: recording is off unless an operator asks for it.
//!
//! [`RecordReader`] validates a file and yields its frames; [`Replay`] plays them back. The layout
//! lives in [`format`].

pub mod format;
pub mod reader;
pub mod replay;
pub mod writer;

use std::io;

use thiserror::Error;

pub use format::{CaptureRole, FORMAT_VERSION, Flags, MAX_PAYLOAD, RecordHeader, RecordKind};
pub use reader::{Frame, RecordReader};
pub use replay::{Divergence, Replay, ReplayConnection, ReplayOutcome, ReplayTransport, Step};
pub use writer::{
    ConnectionRecorder, RING_RECORDS, RecordHandle, RecordMetrics, RecordSummary, Recording,
};

/// Default size cap of one recording (observability.md §7.3).
pub const DEFAULT_MAX_MB: u64 = 256;

/// Settings of one recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordConfig {
    /// Largest file the recorder may write, in MB of 10^6 bytes.
    pub max_mb: u64,
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            max_mb: DEFAULT_MAX_MB,
        }
    }
}

/// Why a recording cannot be written or read (observability.md §7.6).
#[derive(Debug, Error)]
pub enum RecordError {
    /// The file could not be created, written or read.
    #[error("recording: {0}")]
    Io(#[from] io::Error),
    /// The file is not a netcode recording.
    #[error("not a SixM netcode recording: bad magic at byte 0")]
    BadMagic,
    /// The file layout is another version's.
    #[error("record format {found}, this build reads {FORMAT_VERSION}")]
    FormatVersion {
        /// The version in the file.
        found: u16,
    },
    /// The recorded bytes belong to another wire protocol.
    #[error(
        "recording speaks protocol {found}, this build speaks {own}; \
         re-record with a build at protocol {found} or migrate the file"
    )]
    ProtocolVersion {
        /// The version in the file.
        found: u32,
        /// The version of this build.
        own: u32,
    },
    /// The file ends inside the header or inside a frame.
    #[error("recording is cut short at byte {offset}")]
    Truncated {
        /// Where the incomplete header or frame starts.
        offset: u64,
    },
    /// A header field or a frame holds a value the format does not allow.
    #[error("invalid {what} at byte {offset}")]
    Invalid {
        /// The offending field.
        what: &'static str,
        /// Where it is.
        offset: u64,
    },
    /// The recorder lost something, so a replay would diverge for no fault of the pipeline.
    #[error("the recording is incomplete ({flags:?}), a regression replay needs all of it")]
    Incomplete {
        /// What the header admits to.
        flags: Flags,
    },
    /// Only the client's side of a session can be replayed.
    #[error("this is a server recording, a replay needs a client's")]
    ServerCapture,
}

impl RecordError {
    /// The process exit code a tool reports the refusal with: 3 for the file layout, 4 for the
    /// wire protocol, 1 for anything else.
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::FormatVersion { .. } => 3,
            Self::ProtocolVersion { .. } => 4,
            _ => 1,
        }
    }
}
