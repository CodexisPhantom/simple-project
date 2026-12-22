//! The one error type of `sixm-net`.

use std::error::Error as StdError;
use std::net::IpAddr;

use thiserror::Error;

/// Errors returned by fallible `sixm-net` operations.
#[derive(Debug, Error)]
pub enum NetError {
    /// An underlying socket or stream I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A QUIC or TLS transport operation failed.
    #[error("transport error: {0}")]
    Transport(String),
    /// A QUIC or TLS transport operation failed with an underlying OS I/O error.
    #[error("transport error: {message}: {source}")]
    TransportIo {
        /// What failed.
        message: String,
        /// Underlying OS I/O error, preserving `raw_os_error()`.
        #[source]
        source: std::io::Error,
    },
    /// A configuration value is missing or invalid.
    #[error("invalid network configuration: {0}")]
    Config(String),
    /// A datagram payload exceeds the effective payload cap.
    #[error("datagram of {len} bytes exceeds the {cap}-byte cap")]
    DatagramTooLarge {
        /// Payload length that was offered.
        len: usize,
        /// Effective cap in bytes (configured cap clamped to the negotiated maximum).
        cap: usize,
    },
    /// A reliable-stream frame exceeds the configured maximum.
    #[error("stream frame of {len} bytes exceeds the {max}-byte maximum")]
    FrameTooLarge {
        /// Frame length from the prefix or offered by the caller.
        len: usize,
        /// Configured maximum frame payload.
        max: usize,
    },
    /// The caller's output buffer cannot hold the frame.
    #[error("output buffer is {capacity} bytes; need {needed}")]
    BufferTooSmall {
        /// Frame payload length that must fit.
        needed: usize,
        /// Available output capacity.
        capacity: usize,
    },
    /// The stream ended before the expected bytes arrived.
    #[error("stream closed after {got} of {needed} bytes")]
    UnexpectedEof {
        /// Bytes still expected.
        needed: usize,
        /// Bytes actually read before the stream ended.
        got: usize,
    },
    /// A message could not be encoded or decoded.
    #[error("protocol error: {0}")]
    Proto(#[from] sixm_proto::Error),
    /// The per-IP half-open stub cap was reached.
    #[error("too many half-open connections from {ip}: limit {limit}")]
    HalfOpenPerIp {
        /// Source address of the refused peer.
        ip: IpAddr,
        /// Maximum live stubs allowed from one source IP.
        limit: usize,
    },
    /// The total half-open stub cap was reached.
    #[error("too many half-open connections: limit {limit}")]
    HalfOpenTotal {
        /// Maximum live stubs allowed across all source IPs.
        limit: usize,
    },
}

impl NetError {
    /// Returns the underlying OS I/O error, walking the `source()` chain.
    pub fn io_error(&self) -> Option<&std::io::Error> {
        let mut source: Option<&(dyn StdError + 'static)> = Some(self);
        while let Some(cause) = source {
            if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                return Some(io);
            }
            source = cause.source();
        }
        None
    }
}

/// The result type used by fallible `sixm-net` operations.
pub type Result<T> = std::result::Result<T, NetError>;
