//! The one error type of `sixm-net`.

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

/// The result type used by fallible `sixm-net` operations.
pub type Result<T> = std::result::Result<T, NetError>;
