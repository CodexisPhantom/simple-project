//! The `Hello` / `Welcome` / `Reject` exchange on stream 0 (networking.md §3).
//!
//! [`accept`] is the server's side and [`join`] the client's. The gates run in a fixed order: the
//! connection rate of the source IP, the time limit, protocol and `bitcode` versions, the rest of
//! the `Hello`, the game build, the credential, and capacity last, so that a full server still
//! tells a stale client that it is stale. The versions are read on their own, before anything else
//! of the `Hello` is interpreted and long before any `bitcode` decode.

mod client;
mod server;

use sixm_proto::version::BUILD_DATA_SCHEMA;
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, check_compatible, read_hello_versions};

pub use client::{JoinError, Joined, join};
pub use server::{Accepted, HandshakeError, ServerSettings, accept};

use crate::session::{BuildId, Rejection};

/// `CONNECTION_CLOSE` code for a peer that did not complete its `Hello` in time.
pub const CLOSE_HANDSHAKE_TIMEOUT: u32 = 0x20;
/// `CONNECTION_CLOSE` code for a source IP that opened too many connections.
pub const CLOSE_RATE_LIMITED: u32 = 0x21;
/// `CONNECTION_CLOSE` code for a client that broke the rules too often (networking.md §7.3).
pub const CLOSE_VALIDATION: u32 = 0x22;
/// `CONNECTION_CLOSE` code for a client that does not read what it is sent.
pub const CLOSE_TOO_SLOW: u32 = 0x23;
/// `CONNECTION_CLOSE` code for a client that a script of the server kicked.
pub const CLOSE_KICKED: u32 = 0x24;

/// The gates that need nothing but the bytes: versions, then layout, then game build.
///
/// `decode` is only called once the versions match, because a peer of another version may lay out
/// everything after them differently.
fn check_hello(
    bytes: &[u8],
    server_build: Option<BuildId>,
    decode: impl FnOnce(&[u8]) -> sixm_proto::Result<Hello>,
) -> Result<Hello, Rejection> {
    let (protocol, bitcode) = read_hello_versions(bytes).map_err(Rejection::Malformed)?;
    // `Hello` carries no build-data schema: a client on another one has another protocol version.
    check_compatible(
        protocol,
        PROTOCOL,
        bitcode,
        PINNED_BITCODE_WIRE,
        BUILD_DATA_SCHEMA,
        BUILD_DATA_SCHEMA,
    )
    .map_err(Rejection::Protocol)?;

    let hello = decode(bytes).map_err(Rejection::Malformed)?;
    let client = BuildId::from_hello(&hello);
    match server_build {
        Some(server) if server != client => Err(Rejection::Build { client, server }),
        _ => Ok(hello),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use sixm_proto::{Hello, Incompatible, PINNED_BITCODE_WIRE, PROTOCOL, ProtocolVersion};

    use super::check_hello;
    use crate::session::{BuildId, Rejection};

    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 7,
            game_build_hash: 9,
            dev_name: Some("bot-1".to_owned()),
            ticket: None,
        }
    }

    /// networking.md §6, tests row 5: the version decision precedes every other read.
    #[test]
    fn a_version_mismatch_never_enters_the_decoder() {
        let newer = ProtocolVersion { major: 0, minor: 9 };
        let bumped_protocol = Hello {
            protocol: newer,
            ..hello()
        };
        let bumped_bitcode = Hello {
            bitcode: 0x0009,
            ..hello()
        };
        let calls = Cell::new(0);
        for (peer, expected) in [
            (
                bumped_protocol,
                Incompatible::Protocol {
                    client: newer,
                    server: PROTOCOL,
                },
            ),
            (
                bumped_bitcode,
                Incompatible::Bitcode {
                    client: 9,
                    server: PINNED_BITCODE_WIRE,
                },
            ),
        ] {
            let mut bytes = peer.encode().expect("encode");
            bytes.truncate(8);
            bytes.extend_from_slice(&[0xFF; 40]);
            let refused = check_hello(&bytes, None, |bytes| {
                calls.set(calls.get() + 1);
                Hello::decode(bytes)
            });
            assert_eq!(refused, Err(Rejection::Protocol(expected)));
        }
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn trailing_bytes_stop_before_the_build_gate() {
        let mut bytes = hello().encode().expect("encode");
        bytes.push(0);
        let other_build = BuildId {
            timestamp: 1,
            hash: 1,
        };
        let refused = check_hello(&bytes, Some(other_build), Hello::decode).expect_err("refused");
        assert_eq!(
            refused,
            Rejection::Malformed(sixm_proto::Error::TrailingBytes { extra: 1 })
        );
        assert_eq!(refused.wire_code(), 0x10);
    }

    #[test]
    fn the_build_gate_only_runs_when_the_server_names_its_build() {
        let bytes = hello().encode().expect("encode");
        let client = BuildId {
            timestamp: 7,
            hash: 9,
        };
        let server = BuildId {
            timestamp: 7,
            hash: 10,
        };
        assert_eq!(check_hello(&bytes, None, Hello::decode), Ok(hello()));
        assert_eq!(
            check_hello(&bytes, Some(client), Hello::decode),
            Ok(hello())
        );
        assert_eq!(
            check_hello(&bytes, Some(server), Hello::decode),
            Err(Rejection::Build { client, server })
        );
    }
}
