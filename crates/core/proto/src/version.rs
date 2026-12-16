//! Protocol version axes, ALPN and the exact-match compatibility check.

use std::fmt;

/// Default UDP port for a SixM server (networking.md §11).
pub const DEFAULT_PORT: u16 = 30210;

/// Build-data schema version this code understands. The build data loader
/// owns the files; this crate owns the constant the compatibility check
/// compares (networking.md §11).
pub const BUILD_DATA_SCHEMA: u16 = 1;

/// The exact `bitcode` crate version pinned in the workspace `Cargo.toml`.
/// Mirrored from `[workspace.dependencies]`; `tests/pinned_bitcode.rs` checks
/// `Cargo.lock` against it and names both versions on a mismatch.
pub const PINNED_BITCODE: &str = "0.6.9";

/// Major and minor of [`PINNED_BITCODE`], encoded for the `Hello` header and
/// `Reject` payload. A `bitcode` upgrade is a protocol version bump
/// (ADR-0016), so this constant moves with the pin.
pub const PINNED_BITCODE_WIRE: u16 = encode_version(ProtocolVersion { major: 0, minor: 6 });

/// A wire version packed as major in the high byte and minor in the low byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProtocolVersion {
    /// Version major.
    pub major: u8,
    /// Version minor.
    pub minor: u8,
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The SixM wire protocol version this build speaks (networking.md §11).
pub const PROTOCOL: ProtocolVersion = ProtocolVersion { major: 0, minor: 1 };

/// Encodes a protocol version as the 16-bit wire value: major high byte, minor
/// low byte.
pub const fn encode_version(version: ProtocolVersion) -> u16 {
    ((version.major as u16) << 8) | version.minor as u16
}

/// Decodes a 16-bit wire version into its major and minor parts.
pub const fn decode_version(raw: u16) -> ProtocolVersion {
    ProtocolVersion {
        major: (raw >> 8) as u8,
        minor: (raw & 0x00FF) as u8,
    }
}

/// The QUIC ALPN protocol identifier for [`PROTOCOL`].
pub fn alpn() -> &'static [u8] {
    b"sixm/0.1"
}

/// Which exact-match version axis refused a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incompatible {
    /// The two sides speak different protocol versions.
    Protocol {
        /// Client's protocol version.
        client: ProtocolVersion,
        /// Server's protocol version.
        server: ProtocolVersion,
    },
    /// The two sides were compiled with different `bitcode` major.minor
    /// versions.
    Bitcode {
        /// Client's `bitcode` major.minor wire value.
        client: u16,
        /// Server's `bitcode` major.minor wire value.
        server: u16,
    },
    /// The two sides use different build-data schema versions.
    BuildDataSchema {
        /// Client's build-data schema version.
        client: u16,
        /// Server's build-data schema version.
        server: u16,
    },
}

impl fmt::Display for Incompatible {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol { client, server } => {
                write!(
                    f,
                    "protocol mismatch: client speaks {client}, server speaks {server}"
                )
            }
            Self::Bitcode { client, server } => write!(
                f,
                "bitcode mismatch: client build uses {}, server build uses {}",
                decode_version(*client),
                decode_version(*server)
            ),
            Self::BuildDataSchema { client, server } => write!(
                f,
                "build-data schema mismatch: client uses {client}, server uses {server}"
            ),
        }
    }
}

impl std::error::Error for Incompatible {}

/// Exact-match compatibility on all three version axes (networking.md §11):
/// protocol, `bitcode` major.minor and build-data schema. There is no
/// negotiation and no partial match.
pub fn check_compatible(
    client: ProtocolVersion,
    server: ProtocolVersion,
    client_bitcode: u16,
    server_bitcode: u16,
    client_schema: u16,
    server_schema: u16,
) -> std::result::Result<(), Incompatible> {
    if client != server {
        return Err(Incompatible::Protocol { client, server });
    }
    if client_bitcode != server_bitcode {
        return Err(Incompatible::Bitcode {
            client: client_bitcode,
            server: server_bitcode,
        });
    }
    if client_schema != server_schema {
        return Err(Incompatible::BuildDataSchema {
            client: client_schema,
            server: server_schema,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        BUILD_DATA_SCHEMA, Incompatible, PINNED_BITCODE, PINNED_BITCODE_WIRE, PROTOCOL,
        ProtocolVersion, alpn, check_compatible, decode_version, encode_version,
    };

    fn admits(client_protocol: ProtocolVersion, bitcode: u16, schema: u16) -> bool {
        check_compatible(
            client_protocol,
            PROTOCOL,
            bitcode,
            PINNED_BITCODE_WIRE,
            schema,
            BUILD_DATA_SCHEMA,
        )
        .is_ok()
    }

    #[test]
    fn version_round_trips_major_and_minor() {
        let version = ProtocolVersion { major: 0, minor: 1 };
        assert_eq!(encode_version(version), 0x0001);
        assert_eq!(decode_version(0x0001), version);
        let higher = ProtocolVersion { major: 2, minor: 3 };
        assert_eq!(encode_version(higher), 0x0203);
        assert_eq!(decode_version(0x0203), higher);
    }

    #[test]
    fn protocol_and_alpn_are_the_plan_values() {
        assert_eq!(PROTOCOL, ProtocolVersion { major: 0, minor: 1 });
        assert_eq!(alpn(), b"sixm/0.1");
        assert_eq!(PINNED_BITCODE, "0.6.9");
        assert_eq!(
            PINNED_BITCODE_WIRE,
            encode_version(ProtocolVersion { major: 0, minor: 6 })
        );
    }

    #[test]
    fn exact_match_on_all_three_axes_admits() {
        assert!(admits(PROTOCOL, PINNED_BITCODE_WIRE, BUILD_DATA_SCHEMA));
    }

    #[test]
    fn one_minor_protocol_bump_rejects_with_protocol() {
        let bumped = ProtocolVersion {
            major: PROTOCOL.major,
            minor: PROTOCOL.minor + 1,
        };
        assert_eq!(
            check_compatible(
                bumped,
                PROTOCOL,
                PINNED_BITCODE_WIRE,
                PINNED_BITCODE_WIRE,
                BUILD_DATA_SCHEMA,
                BUILD_DATA_SCHEMA,
            ),
            Err(Incompatible::Protocol {
                client: bumped,
                server: PROTOCOL,
            })
        );
    }

    #[test]
    fn one_minor_bitcode_bump_rejects_with_bitcode() {
        let bumped = decode_version(PINNED_BITCODE_WIRE);
        let bumped_wire = encode_version(ProtocolVersion {
            major: bumped.major,
            minor: bumped.minor + 1,
        });
        assert_eq!(
            check_compatible(
                PROTOCOL,
                PROTOCOL,
                bumped_wire,
                PINNED_BITCODE_WIRE,
                BUILD_DATA_SCHEMA,
                BUILD_DATA_SCHEMA,
            ),
            Err(Incompatible::Bitcode {
                client: bumped_wire,
                server: PINNED_BITCODE_WIRE,
            })
        );
    }

    #[test]
    fn one_minor_schema_bump_rejects_with_build_data_schema() {
        assert_eq!(
            check_compatible(
                PROTOCOL,
                PROTOCOL,
                PINNED_BITCODE_WIRE,
                PINNED_BITCODE_WIRE,
                BUILD_DATA_SCHEMA + 1,
                BUILD_DATA_SCHEMA,
            ),
            Err(Incompatible::BuildDataSchema {
                client: BUILD_DATA_SCHEMA + 1,
                server: BUILD_DATA_SCHEMA,
            })
        );
    }

    #[test]
    fn no_combination_of_partial_matches_admits() {
        let bumped_protocol = ProtocolVersion {
            major: PROTOCOL.major,
            minor: PROTOCOL.minor + 1,
        };
        let bumped_bitcode = PINNED_BITCODE_WIRE + 1;
        let bumped_schema = BUILD_DATA_SCHEMA + 1;
        let cases = [
            (bumped_protocol, PINNED_BITCODE_WIRE, BUILD_DATA_SCHEMA),
            (bumped_protocol, bumped_bitcode, BUILD_DATA_SCHEMA),
            (bumped_protocol, PINNED_BITCODE_WIRE, bumped_schema),
            (bumped_protocol, bumped_bitcode, bumped_schema),
            (PROTOCOL, bumped_bitcode, BUILD_DATA_SCHEMA),
            (PROTOCOL, bumped_bitcode, bumped_schema),
            (PROTOCOL, PINNED_BITCODE_WIRE, bumped_schema),
        ];
        for (protocol, bitcode, schema) in cases {
            assert!(
                !admits(protocol, bitcode, schema),
                "admitted {protocol:?} {bitcode} {schema}"
            );
        }
    }
}
