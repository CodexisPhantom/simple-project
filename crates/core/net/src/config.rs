//! Network defaults: port, ALPN, datagram caps and connection limits.

use std::num::NonZeroU32;
use std::time::Duration;

use sixm_proto::limits::{MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD};
use sixm_proto::{DEFAULT_PORT, alpn};

use crate::session::CONNECTIONS_PER_MINUTE_PER_IP;

/// Maximum concurrent bidirectional streams per connection: stream 0 for the
/// handshake and one stream for control messages (networking.md §2.1).
pub const MAX_CONCURRENT_BIDI_STREAMS: u32 = 2;

/// Files of a resource package a server may have on their way to one client, each on a stream it
/// opens (networking.md §4.2).
pub const MAX_FILE_STREAMS: u32 = 4;

/// Default of the half-open stubs allowed from one source IP (networking.md §2.4).
pub const MAX_HALF_OPEN_PER_IP: usize = 8;

/// Time from connect to a complete `Hello` before the stub is freed
/// (networking.md §2.4).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// QUIC connection idle timeout before the session is closed (networking.md §7.5).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Developer-mode capacity; also the default used to derive the half-open cap
/// `2 x capacity + 16` (networking.md §2.4).
pub const DEFAULT_CAPACITY: usize = 8;

/// Configuration for one network transport and its server limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetConfig {
    /// UDP port a server binds by default ([`sixm_proto::DEFAULT_PORT`]).
    pub port: u16,
    /// TLS ALPN identifier the server requires ([`sixm_proto::alpn`]).
    pub alpn: Vec<u8>,
    /// Hard cap on one outgoing datagram payload in bytes, clamped at runtime to
    /// the peer's negotiated maximum.
    pub max_datagram_payload: usize,
    /// Target payload for one snapshot datagram in bytes.
    pub target_datagram_payload: usize,
    /// Server player capacity used to derive the total half-open stub cap.
    pub capacity: usize,
    /// Maximum half-open stubs allowed from one source IP.
    pub max_half_open_per_ip: usize,
    /// New connections one source IP may open in a minute.
    pub connections_per_minute_per_ip: NonZeroU32,
    /// Handshake timeout from connect to a complete `Hello`.
    pub handshake_timeout: Duration,
    /// QUIC connection idle timeout.
    pub idle_timeout: Duration,
    /// Refuse peers whose game build differs from the server's.
    pub require_same_build: bool,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            alpn: alpn().to_vec(),
            max_datagram_payload: MAX_DATAGRAM_PAYLOAD,
            target_datagram_payload: TARGET_DATAGRAM_PAYLOAD,
            capacity: DEFAULT_CAPACITY,
            max_half_open_per_ip: MAX_HALF_OPEN_PER_IP,
            connections_per_minute_per_ip: NonZeroU32::MIN
                .saturating_add(CONNECTIONS_PER_MINUTE_PER_IP - 1),
            handshake_timeout: HANDSHAKE_TIMEOUT,
            idle_timeout: IDLE_TIMEOUT,
            require_same_build: true,
        }
    }
}

impl NetConfig {
    /// Total half-open stub cap: `2 x capacity + 16` (networking.md §2.4).
    pub fn max_half_open(&self) -> usize {
        self.capacity.saturating_mul(2).saturating_add(16)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_CAPACITY, HANDSHAKE_TIMEOUT, IDLE_TIMEOUT, MAX_CONCURRENT_BIDI_STREAMS,
        MAX_FILE_STREAMS, MAX_HALF_OPEN_PER_IP, NetConfig,
    };
    use std::time::Duration;

    #[test]
    fn defaults_match_the_networking_plan() {
        let config = NetConfig::default();
        assert_eq!(config.port, sixm_proto::DEFAULT_PORT);
        assert_eq!(config.alpn, sixm_proto::alpn());
        assert_eq!(
            config.max_datagram_payload,
            sixm_proto::MAX_DATAGRAM_PAYLOAD
        );
        assert_eq!(
            config.target_datagram_payload,
            sixm_proto::TARGET_DATAGRAM_PAYLOAD
        );
        assert_eq!(config.capacity, DEFAULT_CAPACITY);
        assert_eq!(config.max_half_open_per_ip, MAX_HALF_OPEN_PER_IP);
        assert_eq!(config.connections_per_minute_per_ip.get(), 10);
        assert_eq!(config.handshake_timeout, HANDSHAKE_TIMEOUT);
        assert_eq!(config.idle_timeout, IDLE_TIMEOUT);
        assert_eq!(MAX_CONCURRENT_BIDI_STREAMS, 2);
        assert_eq!(MAX_FILE_STREAMS, 4);
        assert_eq!(config.handshake_timeout, Duration::from_secs(5));
        assert_eq!(config.max_half_open(), 32);
        assert!(config.require_same_build);
    }

    #[test]
    fn half_open_total_scales_with_capacity() {
        let config = NetConfig {
            capacity: 128,
            ..NetConfig::default()
        };
        assert_eq!(config.max_half_open(), 272);
    }
}
