//! Byte layout of a recording (observability.md §7.2): a 128-byte header, then frames of a 16-byte
//! header and up to [`MAX_PAYLOAD`] bytes. Little-endian throughout.

use sixm_proto::limits::TARGET_DATAGRAM_PAYLOAD;
use sixm_proto::{PROTOCOL, encode_version};

use super::RecordError;

/// First bytes of every recording.
pub const MAGIC: [u8; 8] = *b"SIXMSREC";
/// Version of the file layout. What the payloads mean is versioned apart, by the wire protocol.
pub const FORMAT_VERSION: u16 = 1;
/// Size of the file header.
pub const HEADER_BYTES: usize = 128;
/// Size of a frame header.
pub const FRAME_HEADER_BYTES: usize = 16;
/// Largest payload one frame carries.
pub const MAX_PAYLOAD: usize = TARGET_DATAGRAM_PAYLOAD;
/// Largest frame.
pub const MAX_FRAME_BYTES: usize = FRAME_HEADER_BYTES + MAX_PAYLOAD;
/// Where the header flags are, for the writer to update them in place.
pub const FLAGS_OFFSET: u64 = 10;

const LABEL_OFFSET: usize = 64;

/// Which side of the session wrote the recording.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureRole {
    /// What one client received and sent.
    Client = 0,
    /// What the server received and sent, for every client.
    Server = 1,
}

/// What a recording is missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(u16);

impl Flags {
    /// The size cap stopped the recorder; the file is a valid prefix.
    pub const TRUNCATED: Self = Self(1);
    /// Records were lost, so a replay of the file is inexact.
    pub const DROPPED: Self = Self(1 << 1);
    /// A write failed and stopped the recorder.
    pub const STOPPED_ON_ERROR: Self = Self(1 << 2);

    const ALL: u16 = 0b111;

    /// Whether every flag of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether the recording is complete.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(super) fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub(super) const fn to_bytes(self) -> [u8; 2] {
        self.0.to_le_bytes()
    }
}

/// The file header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordHeader {
    /// What the recording is missing. A new recording starts complete.
    pub flags: Flags,
    /// Wire protocol the payloads follow.
    pub protocol_version: u32,
    /// PE timestamp of the game build; 0 for a bot.
    pub game_build_timestamp: u32,
    /// First 12 bytes of the SHA-256 of the game image; 0 for a bot.
    pub image_hash: [u8; 12],
    /// The recorded session.
    pub session: u64,
    /// When the recording started, in Unix milliseconds.
    pub created_unix_ms: u64,
    /// Simulation tick rate.
    pub tick_rate_hz: u32,
    /// SixM version that wrote the file: major, minor, patch.
    pub sixm_version: [u16; 3],
    /// Which side wrote the file.
    pub role: CaptureRole,
    /// Tick the recording started on.
    pub first_tick: u32,
    /// Free text, cut to 64 bytes.
    pub label: String,
}

impl RecordHeader {
    /// A header for this build's protocol, with every other field empty.
    pub fn new(role: CaptureRole, label: impl Into<String>) -> Self {
        Self {
            flags: Flags::default(),
            protocol_version: own_protocol(),
            game_build_timestamp: 0,
            image_hash: [0; 12],
            session: 0,
            created_unix_ms: 0,
            tick_rate_hz: 30,
            sixm_version: [0; 3],
            role,
            first_tick: 0,
            label: label.into(),
        }
    }

    pub(super) fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut out = [0u8; HEADER_BYTES];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(8, &FORMAT_VERSION.to_le_bytes());
        put(10, &self.flags.to_bytes());
        put(12, &self.protocol_version.to_le_bytes());
        put(16, &self.game_build_timestamp.to_le_bytes());
        put(20, &self.image_hash);
        put(32, &self.session.to_le_bytes());
        put(40, &self.created_unix_ms.to_le_bytes());
        put(48, &self.tick_rate_hz.to_le_bytes());
        for (index, part) in self.sixm_version.iter().enumerate() {
            put(52 + 2 * index, &part.to_le_bytes());
        }
        put(58, &[self.role as u8]);
        put(60, &self.first_tick.to_le_bytes());
        let label = &self.label[..self.label.floor_char_boundary(HEADER_BYTES - LABEL_OFFSET)];
        put(LABEL_OFFSET, label.as_bytes());
        out
    }

    /// Decodes a header; `len` is how much of `bytes` the file really had.
    ///
    /// The versions are judged before any field they govern.
    pub(super) fn decode(bytes: &[u8; HEADER_BYTES], len: usize) -> Result<Self, RecordError> {
        let present = |end: usize| {
            if len >= end {
                Ok(())
            } else {
                Err(RecordError::Truncated { offset: 0 })
            }
        };
        present(MAGIC.len())?;
        if bytes[..MAGIC.len()] != MAGIC {
            return Err(RecordError::BadMagic);
        }
        present(10)?;
        let found = u16::from_le_bytes(array(bytes, 8));
        if found != FORMAT_VERSION {
            return Err(RecordError::FormatVersion { found });
        }
        present(HEADER_BYTES)?;
        let (found, own) = (u32::from_le_bytes(array(bytes, 12)), own_protocol());
        if found != own {
            return Err(RecordError::ProtocolVersion { found, own });
        }

        let flags = u16::from_le_bytes(array(bytes, 10));
        let invalid = |what, offset| RecordError::Invalid { what, offset };
        if flags & !Flags::ALL != 0 {
            return Err(invalid("header flags", FLAGS_OFFSET));
        }
        let role = match bytes[58] {
            0 => CaptureRole::Client,
            1 => CaptureRole::Server,
            _ => return Err(invalid("capture role", 58)),
        };
        let label = bytes[LABEL_OFFSET..].split(|&byte| byte == 0).next();
        let label = std::str::from_utf8(label.unwrap_or_default())
            .map_err(|_| invalid("label", LABEL_OFFSET as u64))?;
        Ok(Self {
            flags: Flags(flags),
            protocol_version: found,
            game_build_timestamp: u32::from_le_bytes(array(bytes, 16)),
            image_hash: array(bytes, 20),
            session: u64::from_le_bytes(array(bytes, 32)),
            created_unix_ms: u64::from_le_bytes(array(bytes, 40)),
            tick_rate_hz: u32::from_le_bytes(array(bytes, 48)),
            sixm_version: [52, 54, 56].map(|at| u16::from_le_bytes(array(bytes, at))),
            role,
            first_tick: u32::from_le_bytes(array(bytes, 60)),
            label: label.to_owned(),
        })
    }
}

/// The wire protocol of this build as a recording stores it.
pub fn own_protocol() -> u32 {
    u32::from(encode_version(PROTOCOL))
}

/// What a frame holds.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    /// A datagram this side received.
    DatagramIn = 1,
    /// A datagram this side sent.
    DatagramOut = 2,
    /// A stream message this side received, without its length prefix.
    StreamIn = 3,
    /// A stream message this side sent, without its length prefix.
    StreamOut = 4,
    /// A session marker. The recorder writes one kind itself, see [`connection_marker`].
    Marker = 5,
    /// A clock sample.
    Clock = 6,
}

impl RecordKind {
    const fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::DatagramIn,
            2 => Self::DatagramOut,
            3 => Self::StreamIn,
            4 => Self::StreamOut,
            5 => Self::Marker,
            6 => Self::Clock,
            _ => return None,
        })
    }
}

/// First payload byte of a connection marker.
const CONNECTION_MARKER: u8 = 1;

/// The payload of the marker that says which connection the following frames belong to.
///
/// A frame has no room for a connection number, and a server capture mixes every client. The
/// writer emits this marker whenever the connection changes.
pub fn connection_marker(connection: u32) -> [u8; 5] {
    let mut out = [CONNECTION_MARKER; 5];
    out[1..].copy_from_slice(&connection.to_le_bytes());
    out
}

/// Reads back [`connection_marker`]; `None` for any other marker.
pub fn marked_connection(payload: &[u8]) -> Option<u32> {
    match payload {
        [CONNECTION_MARKER, connection @ ..] => {
            Some(u32::from_le_bytes(connection.try_into().ok()?))
        }
        _ => None,
    }
}

/// The fixed part of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FrameHeader {
    pub(super) kind: RecordKind,
    pub(super) len: u16,
    pub(super) tick: u32,
    pub(super) time_us: u64,
}

impl FrameHeader {
    pub(super) fn encode(self) -> [u8; FRAME_HEADER_BYTES] {
        let mut out = [0u8; FRAME_HEADER_BYTES];
        out[0] = self.kind as u8;
        out[2..4].copy_from_slice(&self.len.to_le_bytes());
        out[4..8].copy_from_slice(&self.tick.to_le_bytes());
        out[8..].copy_from_slice(&self.time_us.to_le_bytes());
        out
    }

    /// Decodes the frame header found at byte `offset` of the file.
    pub(super) fn decode(
        bytes: &[u8; FRAME_HEADER_BYTES],
        offset: u64,
    ) -> Result<Self, RecordError> {
        let kind = RecordKind::from_byte(bytes[0]).ok_or(RecordError::Invalid {
            what: "record kind",
            offset,
        })?;
        // The only flag marks frames a replayer made up, which never reach a file.
        if bytes[1] != 0 {
            return Err(RecordError::Invalid {
                what: "record flags",
                offset: offset + 1,
            });
        }
        let len = u16::from_le_bytes(array(bytes, 2));
        if usize::from(len) > MAX_PAYLOAD {
            return Err(RecordError::Invalid {
                what: "record length",
                offset: offset + 2,
            });
        }
        Ok(Self {
            kind,
            len,
            tick: u32::from_le_bytes(array(bytes, 4)),
            time_us: u64::from_le_bytes(array(bytes, 8)),
        })
    }
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    let mut out = [0; N];
    out.copy_from_slice(&bytes[at..at + N]);
    out
}
