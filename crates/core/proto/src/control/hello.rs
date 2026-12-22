//! Fixed-layout `Hello` handshake header (networking.md §3).

use crate::error::{Error, Result};
use crate::version::{ProtocolVersion, decode_version, encode_version};

/// Fixed-layout `Hello` magic (`"SixM"`, networking.md §3).
pub const HELLO_MAGIC: u32 = 0x364D_5849;

/// Maximum encoded `Hello` size, 0.5 KiB (networking.md §2.4, §3).
pub const HELLO_MAX_BYTES: usize = 512;

/// Maximum developer-mode name length in bytes.
pub const MAX_DEV_NAME_BYTES: usize = 256;

/// Fixed length of a join ticket in bytes (security.md §7.2, services.md §3.1).
pub const JOIN_TICKET_BYTES: usize = 163;

/// The fixed-layout little-endian `Hello` handshake header (networking.md §3).
///
/// This message is deliberately not `bitcode`: the version decision must run
/// on a reader that cannot misparse a mismatched peer before any `bitcode`
/// decode executes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// Client protocol version.
    pub protocol: ProtocolVersion,
    /// Major.minor of the `bitcode` version the client was compiled with.
    pub bitcode: u16,
    /// `sixm-client` semver, for logs only.
    pub client_version: u32,
    /// PE timestamp from the client's build data.
    pub game_build_timestamp: u32,
    /// Truncated image hash from the client's build data.
    pub game_build_hash: u64,
    /// Developer-mode name, at most 256 bytes of UTF-8.
    pub dev_name: Option<String>,
    /// Join ticket, exactly 163 bytes when present.
    pub ticket: Option<Vec<u8>>,
}

impl Hello {
    /// Encodes the `Hello` in its fixed little-endian layout.
    pub fn encode(&self) -> Result<Vec<u8>> {
        if let Some(name) = &self.dev_name
            && name.len() > MAX_DEV_NAME_BYTES
        {
            return Err(Error::DevNameTooLong {
                len: name.len(),
                max: MAX_DEV_NAME_BYTES,
            });
        }
        if let Some(ticket) = &self.ticket
            && ticket.len() != JOIN_TICKET_BYTES
        {
            return Err(Error::InvalidTicketLength {
                len: ticket.len(),
                expected: JOIN_TICKET_BYTES,
            });
        }

        let mut out = Vec::with_capacity(HELLO_MAX_BYTES);
        out.extend_from_slice(&HELLO_MAGIC.to_le_bytes());
        out.extend_from_slice(&encode_version(self.protocol).to_le_bytes());
        out.extend_from_slice(&self.bitcode.to_le_bytes());
        out.extend_from_slice(&self.client_version.to_le_bytes());
        out.extend_from_slice(&self.game_build_timestamp.to_le_bytes());
        out.extend_from_slice(&self.game_build_hash.to_le_bytes());

        // 8-bit length field per networking.md §3, with `0` meaning absent,
        // `1..=254` the literal length, and `255` a marker followed by a
        // u16 length so the documented 256-byte name is representable.
        match &self.dev_name {
            None => out.push(0),
            Some(name) => {
                let len = name.len();
                if (1..=254).contains(&len) {
                    out.push(len as u8);
                } else {
                    out.push(255);
                    out.extend_from_slice(&(len as u16).to_le_bytes());
                }
                out.extend_from_slice(name.as_bytes());
            }
        }

        match &self.ticket {
            None => out.extend_from_slice(&0u16.to_le_bytes()),
            Some(ticket) => {
                out.extend_from_slice(&(JOIN_TICKET_BYTES as u16).to_le_bytes());
                out.extend_from_slice(ticket);
            }
        }

        if out.len() > HELLO_MAX_BYTES {
            return Err(Error::HelloTooLarge {
                len: out.len(),
                max: HELLO_MAX_BYTES,
            });
        }
        Ok(out)
    }

    /// Decodes a fixed-layout `Hello`.
    ///
    /// Validation is fail-closed and allocates nothing: magic, every length
    /// against the remaining bytes, UTF-8, the exact ticket width and trailing
    /// bytes are all checked before `dev_name` or `ticket` is copied out.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > HELLO_MAX_BYTES {
            return Err(Error::HelloTooLarge {
                len: bytes.len(),
                max: HELLO_MAX_BYTES,
            });
        }
        let mut cursor = Cursor::new(bytes);

        let magic = cursor.read_u32("magic")?;
        if magic != HELLO_MAGIC {
            return Err(Error::BadMagic { found: magic });
        }
        let protocol = decode_version(cursor.read_u16("protocol")?);
        let bitcode = cursor.read_u16("bitcode")?;
        let client_version = cursor.read_u32("client_version")?;
        let game_build_timestamp = cursor.read_u32("game_build_timestamp")?;
        let game_build_hash = cursor.read_u64("game_build_hash")?;

        let name_marker = cursor.read_u8("dev_name_len")?;
        let dev_name = match name_marker {
            0 => None,
            1..=254 => {
                let raw = cursor.take(usize::from(name_marker), "dev_name")?;
                Some(std::str::from_utf8(raw).map_err(|_| Error::InvalidDevNameUtf8)?)
            }
            _ => {
                // The only remaining `u8` value is 255: extended length.
                let len = usize::from(cursor.read_u16("dev_name_len")?);
                if len > MAX_DEV_NAME_BYTES {
                    return Err(Error::DevNameTooLong {
                        len,
                        max: MAX_DEV_NAME_BYTES,
                    });
                }
                let raw = cursor.take(len, "dev_name")?;
                Some(std::str::from_utf8(raw).map_err(|_| Error::InvalidDevNameUtf8)?)
            }
        };

        let ticket_len = usize::from(cursor.read_u16("ticket_len")?);
        let ticket = match ticket_len {
            0 => None,
            JOIN_TICKET_BYTES => Some(cursor.take(JOIN_TICKET_BYTES, "ticket")?),
            len => {
                return Err(Error::InvalidTicketLength {
                    len,
                    expected: JOIN_TICKET_BYTES,
                });
            }
        };

        if cursor.remaining() != 0 {
            return Err(Error::TrailingBytes {
                extra: cursor.remaining(),
            });
        }

        Ok(Self {
            protocol,
            bitcode,
            client_version,
            game_build_timestamp,
            game_build_hash,
            dev_name: dev_name.map(str::to_owned),
            ticket: ticket.map(<[u8]>::to_vec),
        })
    }
}

/// Reads only the magic and the two version fields of a `Hello`: protocol, then `bitcode`.
///
/// The rest of the layout belongs to the version these fields name, so the compatibility decision
/// is taken on them alone, whatever follows.
pub fn read_hello_versions(bytes: &[u8]) -> Result<(ProtocolVersion, u16)> {
    let mut cursor = Cursor::new(bytes);
    let magic = cursor.read_u32("magic")?;
    if magic != HELLO_MAGIC {
        return Err(Error::BadMagic { found: magic });
    }
    let protocol = decode_version(cursor.read_u16("protocol")?);
    Ok((protocol, cursor.read_u16("bitcode")?))
}

/// Fixed-layout `Hello` reader entry point.
pub fn read_hello(bytes: &[u8]) -> Result<Hello> {
    Hello::decode(bytes)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, n: usize, field: &'static str) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(Error::Truncated { field });
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn read_u8(&mut self, field: &'static str) -> Result<u8> {
        Ok(self.take(1, field)?[0])
    }

    fn read_u16(&mut self, field: &'static str) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take_array(field)?))
    }

    fn read_u32(&mut self, field: &'static str) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take_array(field)?))
    }

    fn read_u64(&mut self, field: &'static str) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take_array(field)?))
    }

    fn take_array<const N: usize>(&mut self, field: &'static str) -> Result<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N, field)?);
        Ok(out)
    }
}
