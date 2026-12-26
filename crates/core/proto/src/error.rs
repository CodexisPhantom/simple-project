//! The one error type of `sixm-proto`.

use thiserror::Error;

use crate::datagram::DatagramKind;
use crate::handle::EntityHandle;

/// Errors returned by fallible `sixm-proto` operations.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum Error {
    /// A fixed-layout `Hello` ended before the field being read.
    #[error("truncated hello while reading {field}")]
    Truncated {
        /// Name of the field that ran past the end of the buffer.
        field: &'static str,
    },
    /// The fixed-layout `Hello` magic did not match [`crate::HELLO_MAGIC`].
    #[error("bad hello magic: found 0x{found:08X}")]
    BadMagic {
        /// The 32-bit word found where the magic was expected.
        found: u32,
    },
    /// A `Hello` exceeded the 0.5 KiB handshake cap.
    #[error("hello is {len} bytes, over the {max}-byte cap")]
    HelloTooLarge {
        /// Actual encoded length.
        len: usize,
        /// Maximum accepted length.
        max: usize,
    },
    /// A developer-mode name exceeded [`crate::MAX_DEV_NAME_BYTES`].
    #[error("developer name is {len} bytes, over the {max}-byte cap")]
    DevNameTooLong {
        /// Actual name length in bytes.
        len: usize,
        /// Maximum accepted name length.
        max: usize,
    },
    /// A developer-mode name was not valid UTF-8.
    #[error("developer name is not valid UTF-8")]
    InvalidDevNameUtf8,
    /// A join ticket was present with a length other than exactly 163 bytes.
    #[error("join ticket is {len} bytes; expected exactly {expected} or absent")]
    InvalidTicketLength {
        /// Length field read from the ticket section.
        len: usize,
        /// Required ticket size.
        expected: usize,
    },
    /// Bytes remained after the last field of a fixed-layout `Hello`.
    #[error("trailing bytes after hello: {extra}")]
    TrailingBytes {
        /// Number of unconsumed bytes.
        extra: usize,
    },
    /// A control frame exceeded [`crate::MAX_CONTROL_FRAME`].
    #[error("control frame is {len} bytes, over the {max}-byte cap")]
    ControlFrameTooLarge {
        /// Actual frame length.
        len: usize,
        /// Maximum accepted frame length.
        max: usize,
    },
    /// A name inside a control frame exceeded [`crate::MAX_NAME_BYTES`].
    #[error("control name is {len} bytes, over the {max}-byte cap")]
    NameTooLong {
        /// Actual name length in bytes.
        len: usize,
        /// Maximum accepted name length.
        max: usize,
    },
    /// The payload of a net event exceeded [`crate::limits::MAX_EVENT_PAYLOAD`].
    #[error("event payload is {len} bytes, over the {max}-byte cap")]
    EventTooLarge {
        /// Actual payload length in bytes.
        len: usize,
        /// Maximum accepted payload length.
        max: usize,
    },
    /// The value of a replicated convar exceeded [`crate::limits::MAX_REPLICATED_CONVAR_BYTES`].
    #[error("convar value is {len} bytes, over the {max}-byte cap")]
    ConvarValueTooLarge {
        /// Actual size in bytes.
        len: usize,
        /// Maximum accepted size.
        max: usize,
    },
    /// A value of a state bag exceeded [`crate::limits::MAX_BAG_VALUE`].
    #[error("state bag value is {len} bytes, over the {max}-byte cap")]
    BagValueTooLarge {
        /// Actual size in bytes.
        len: usize,
        /// Maximum accepted size.
        max: usize,
    },
    /// The caller's output slice could not hold the encoded bytes.
    #[error("output buffer is {capacity} bytes; need {needed}")]
    BufferTooSmall {
        /// Required number of bytes.
        needed: usize,
        /// Available buffer length.
        capacity: usize,
    },
    /// A bit width outside the supported `1..=32` range was requested.
    #[error("invalid bit width {bits}; expected 1..=32")]
    InvalidBitWidth {
        /// The requested width in bits.
        bits: u8,
    },
    /// A bit reader ran past the end of its buffer.
    #[error("bit reader needs {requested} bit(s), only {remaining} remain")]
    TruncatedBits {
        /// Bits requested by the read.
        requested: u32,
        /// Bits remaining in the buffer.
        remaining: u32,
    },
    /// A datagram started with a kind this protocol version does not define.
    #[error("unknown datagram kind {found}")]
    UnknownDatagramKind {
        /// The 3-bit kind read.
        found: u8,
    },
    /// A datagram was given to the decoder of another kind.
    #[error("expected a {expected:?} datagram, found {found:?}")]
    WrongDatagramKind {
        /// The kind the decoder reads.
        expected: DatagramKind,
        /// The kind read.
        found: DatagramKind,
    },
    /// A datagram announced more records than
    /// [`crate::MAX_RECORDS_PER_DATAGRAM`].
    #[error("datagram announces {count} records, over the {max}-record cap")]
    TooManyRecords {
        /// Announced record count.
        count: usize,
        /// Maximum accepted count.
        max: usize,
    },
    /// Bits remained after the last record, or padding was not zero.
    #[error("{bits} unexpected bit(s) in datagram padding")]
    TrailingBits {
        /// Number of offending bits.
        bits: u32,
    },
    /// A snapshot named itself as its baseline.
    #[error("snapshot {seq} cannot be its own baseline")]
    SelfBaseline {
        /// The snapshot's sequence number.
        seq: u16,
    },
    /// A record named a handle the receiver has no entity for.
    #[error("record for unknown handle {handle:?}")]
    UnknownHandle {
        /// The handle read.
        handle: EntityHandle,
    },
    /// A record left fields out, but the receiver has no baseline to take them
    /// from.
    #[error("partial record for {handle:?} without a baseline")]
    MissingBaseline {
        /// The record's handle.
        handle: EntityHandle,
    },
    /// A record mask set a reserved bit or both position forms.
    #[error("invalid record mask {mask:#010b}")]
    InvalidRecordMask {
        /// The mask read.
        mask: u8,
    },
    /// A ped record carried one of the free movement codes.
    #[error("invalid movement state {raw}")]
    InvalidMovement {
        /// The 5-bit code read.
        raw: u8,
    },
    /// The `bitcode` payload was malformed or had trailing bytes.
    #[error("invalid bitcode payload: {reason}")]
    Bitcode {
        /// The pinned `bitcode` decoder's reason.
        reason: String,
    },
}

/// The result type used by fallible `sixm-proto` operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Alias used by callers that qualify the crate's error type by crate name.
pub type ProtoError = Error;
