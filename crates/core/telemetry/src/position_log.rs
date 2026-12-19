//! The D1 position log: format, writer ring, fixed-stride reader and comparison.
//!
//! # Owns
//! The 128-byte header and 32-byte records of observability.md §6.2
//! (`format`), the bounded ring and writer thread (`writer`), the
//! fixed-stride reader (`reader`) and the owner/observer comparison with the
//! D1 thresholds (`compare`).
//!
//! # Must not
//! Wire the owner or observer roles into a binary (`sixm-client-core` and
//! `sixm-bot` do that in M4), parse the `cargo xtask exit-test` CLI, or use
//! `unsafe`.
//!
//! # Depends on
//! Nothing outside `std` and `thiserror`. `sixm-telemetry` sits below
//! `sixm-common`, so the log stores entity index and generation as two `u32`
//! fields and defines its own small id newtypes.
//!
//! # Entry points
//! [`PositionLogHeader`], [`SampleRole`], [`Sample`], [`SampleFlags`],
//! [`EventSample`], [`EventKind`], [`ClockSample`], [`Record`] and the
//! [`SessionId`], [`PeerId`] and [`BuildId`] newtypes; [`PositionLogWriter`]
//! (open with [`PositionLogWriter::create`]), [`PositionLogReader`] and
//! [`read_position_log`], [`Thresholds`] and [`compare`].

pub mod compare;
pub mod format;
pub mod reader;
pub mod writer;

use std::fmt;
use std::ops::{BitOr, BitOrAssign};

pub use compare::{
    Comparison, EntityError, EntityKind, Exclusion, Gap, GapSide, JoinCheck, Thresholds, Violation,
    WorstSample, compare,
};
pub use format::{FORMAT_VERSION, HEADER_SIZE, MAGIC, RECORD_SIZE, SAMPLE_PERIOD_TICKS};
pub use reader::{PositionLogReader, read_position_log};
pub use writer::{PositionLogStats, PositionLogWriter};

/// Which side of the D1 comparison wrote a position log (observability.md §6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SampleRole {
    /// The rendered view of remote entities, written by a client.
    Observer = 0,
    /// The authoritative simulation of its own entities, written by an owner.
    Owner = 1,
}

impl SampleRole {
    /// The byte stored in the header's role field.
    pub const fn to_byte(self) -> u8 {
        self as u8
    }

    /// Decodes the header's role byte; `None` for any value other than 0 or 1.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Observer),
            1 => Some(Self::Owner),
            _ => None,
        }
    }

    /// The lowercase name used in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Observer => "observer",
            Self::Owner => "owner",
        }
    }
}

impl fmt::Display for SampleRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A session identifier carried in the position log header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// A peer identifier carried in the position log header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId(pub u16);

/// The game build identity stored in the header (observability.md §6.2).
///
/// Both fields are zero for a bot, which has no game image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuildId {
    /// The game image's PE timestamp.
    pub pe_timestamp: u32,
    /// The first 12 bytes of the game image's SHA-256.
    pub image_hash: [u8; 12],
}

/// The fields of the 128-byte position log header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PositionLogHeader {
    /// Which comparison side wrote the file.
    pub role: SampleRole,
    /// The `sixm-proto` protocol version the writer spoke.
    pub protocol_version: u32,
    /// Server tick rate in Hz.
    pub tick_rate_hz: u32,
    /// Game build identity; `None` is written as zeros (a bot).
    pub game_build: Option<BuildId>,
    /// The first tick the session logged.
    pub first_tick: u32,
    /// The session whose logs may be paired with this one.
    pub session: SessionId,
    /// The peer that wrote the file.
    pub peer: PeerId,
    /// Wall-clock start time in Unix milliseconds.
    pub start_unix_ms: i64,
    /// Free-form label, UTF-8, NUL-padded to 64 bytes on disk.
    pub label: String,
}

/// The flag bits of a `SAMPLE` record (observability.md §6.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SampleFlags(u8);

impl SampleFlags {
    /// Bit 0: the sampled entity is a vehicle.
    pub const VEHICLE: Self = Self(1 << 0);
    /// Bit 1: the owner is currently inside a vehicle.
    pub const IN_VEHICLE: Self = Self(1 << 1);
    /// Bit 2: the sample is the owner's own entity.
    pub const OWNER_IS_SELF: Self = Self(1 << 2);
    /// Bit 3: the observer displayed an extrapolated pose.
    pub const EXTRAPOLATED: Self = Self(1 << 3);

    /// Builds flags from the low four bits; reserved bits are discarded.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x0F)
    }

    /// The wire bits of these flags.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether every bit in `other` is set in these flags.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Whether no flag bit is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for SampleFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SampleFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// A `SAMPLE` record: one entity pose at one server tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Server tick the sample represents.
    pub tick: u32,
    /// Entity slot index (`sixm-common::EntityId::index`).
    pub entity_index: u32,
    /// Entity generation (`sixm-common::EntityId::generation`).
    pub entity_generation: u32,
    /// Sample flag bits.
    pub flags: SampleFlags,
    /// Seat (0 driver, 255 not in a vehicle).
    pub seat: u8,
    /// Position in metres `[x, y, z]`.
    pub position: [f32; 3],
    /// Heading in radians.
    pub heading_rad: f32,
    /// Speed in metres per second.
    pub speed_mps: f32,
}

/// The event codes of an `EVENT` record (observability.md §6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EventKind {
    /// A remote entity became visible to an observer.
    JoinVisible = 1,
    /// A remote entity left an observer's view.
    LeaveVisible = 2,
    /// The owner's own spawn completed.
    OwnSpawnDone = 3,
    /// The owner's own entity despawned.
    OwnDespawn = 4,
    /// Ownership of an entity was gained.
    OwnershipGained = 5,
    /// Ownership of an entity was lost.
    OwnershipLost = 6,
    /// A peer disconnected.
    Disconnect = 7,
    /// A peer reconnected.
    Reconnect = 8,
}

impl EventKind {
    /// The byte stored in an `EVENT` record.
    pub const fn to_byte(self) -> u8 {
        self as u8
    }

    /// Decodes an event byte; `None` outside 1..=8.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::JoinVisible),
            2 => Some(Self::LeaveVisible),
            3 => Some(Self::OwnSpawnDone),
            4 => Some(Self::OwnDespawn),
            5 => Some(Self::OwnershipGained),
            6 => Some(Self::OwnershipLost),
            7 => Some(Self::Disconnect),
            8 => Some(Self::Reconnect),
            _ => None,
        }
    }

    /// The lowercase name used in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::JoinVisible => "join_visible",
            Self::LeaveVisible => "leave_visible",
            Self::OwnSpawnDone => "own_spawn_done",
            Self::OwnDespawn => "own_despawn",
            Self::OwnershipGained => "ownership_gained",
            Self::OwnershipLost => "ownership_lost",
            Self::Disconnect => "disconnect",
            Self::Reconnect => "reconnect",
        }
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An `EVENT` record: a lifecycle marker on the same tick axis as [`Sample`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EventSample {
    /// Which event happened.
    pub event: EventKind,
    /// Server tick of the event.
    pub tick: u32,
    /// Entity slot index.
    pub entity_index: u32,
    /// Entity generation.
    pub entity_generation: u32,
    /// The other peer involved, when the event names one.
    pub other_peer: u64,
}

/// A `CLOCK` record: the observer's server-tick clock model sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClockSample {
    /// Server tick the clock sample was taken at.
    pub tick: u32,
    /// Server-tick offset from local time in microseconds.
    pub offset_us: i64,
    /// Round-trip time in microseconds.
    pub rtt_us: u16,
    /// Estimated clock uncertainty in microseconds.
    pub uncertainty_us: u16,
    /// Local monotonic timestamp in microseconds.
    pub local_monotonic_us: u64,
}

/// One 32-byte record, decoded into its kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Record {
    /// A `SAMPLE` record.
    Sample(Sample),
    /// An `EVENT` record.
    Event(EventSample),
    /// A `CLOCK` record.
    Clock(ClockSample),
}
