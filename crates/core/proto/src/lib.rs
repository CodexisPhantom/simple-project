//! Wire protocol: message types, the protocol version, limits and bit-packing.
//!
//! # Owns
//! Wire messages, the protocol version, quantized bit-packed encoding (D16), the
//! per-client entity handle table ([`EntityHandle`], [`HandleTable`]), the
//! transport/control limits, the fixed-layout `Hello` header, and the
//! `bitcode`-derived control messages and their framing (networking.md §2-§3, §11).
//!
//! # Must not
//! Perform I/O or own a transport; that is `sixm-net`.
//! Know game types or native ids.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` (shared ids: [`sixm_common::EntityId`] keys the handle table),
//! and the exact pinned `bitcode` version in the workspace manifest
//! ([`PINNED_BITCODE`]).
//!
//! # Entry points
//! [`EntityHandle`], [`HandleTable`], [`HandleTableError`] and [`MAX_HANDLES`]
//! (module `handle`); [`PROTOCOL`], [`alpn`], [`PINNED_BITCODE`],
//! [`BUILD_DATA_SCHEMA`], [`DEFAULT_PORT`], [`ProtocolVersion`],
//! [`Incompatible`] and [`check_compatible`] (module `version`);
//! [`MAX_DATAGRAM_PAYLOAD`], [`TARGET_DATAGRAM_PAYLOAD`],
//! [`MAX_RECORDS_PER_DATAGRAM`], [`MAX_CONTROL_FRAME`] and [`MAX_NAME_BYTES`]
//! (module `limits`); [`Hello`], [`read_hello`], [`read_hello_versions`], [`Welcome`], [`Reject`],
//! [`RejectCode`], [`ControlMessage`], [`frame_control`], [`read_control`] and
//! the control payload types (module `control`); [`BitWriter`] and [`BitReader`]
//! (module `bitbuf`); [`CoordCodec`], [`AngleCodec`], [`VelocityCodec`],
//! [`MovementState`] and [`PED_SPEED_BITS`] (module `quant`); [`PedState`],
//! [`VehicleState`] and [`Occupancy`] (module `state`); [`Record`] and
//! [`Baseline`] (module `record`); [`DatagramKind`] (module `datagram`) and the
//! encoder and decoder of each kind (modules `snapshot`, `update`, `echo`);
//! [`Error`],
//! [`ProtoError`] and [`Result`] (module `error`).
#![forbid(unsafe_code)]

pub mod bitbuf;
pub mod codes;
pub mod control;
pub mod datagram;
pub mod echo;
pub mod error;
mod generated;
pub mod handle;
pub mod limits;
pub mod quant;
pub mod record;
pub mod snapshot;
pub mod state;
pub mod update;
pub mod version;

pub use bitbuf::{BitReader, BitWriter};
pub use codes::{PedCodes, VehicleCodes};
pub use control::{
    AdvertisedFile, AdvertisedResource, BagScope, BagValue, CapKind, ControlMessage,
    CreateDenyReason, DenyReason, EntityKind, HELLO_MAGIC, HELLO_MAX_BYTES, Hello,
    JOIN_TICKET_BYTES, LeaveReason, MAX_DEV_NAME_BYTES, OperatorStatement, Owner, REJECT_AUTH,
    REJECT_BANNED, REJECT_BUILD, REJECT_CAPACITY, REJECT_PROTOCOL, Reject, RejectCode,
    ResourceFileHeader, ResourceWant, Seat, TakebackReason, TransferFailReason, TransferFailure,
    WantFile, Welcome, encode_control, frame_control, read_control, read_hello,
    read_hello_versions,
};
pub use datagram::{DatagramDecoder, DatagramEncoder, DatagramHeader, DatagramKind};
pub use echo::{EchoDecoder, EchoEncoder, EchoHeader};
pub use error::{Error, ProtoError, Result};
pub use handle::{EntityHandle, HandleTable, HandleTableError, MAX_HANDLES};
pub use limits::{
    MAX_CONTROL_FRAME, MAX_DATAGRAM_PAYLOAD, MAX_NAME_BYTES, MAX_RECORDS_PER_DATAGRAM,
    TARGET_DATAGRAM_PAYLOAD,
};
pub use quant::{AngleCodec, CoordCodec, MovementState, PED_SPEED_BITS, SpeedCodec, VelocityCodec};
pub use record::{Baseline, Record};
pub use snapshot::{SnapshotDecoder, SnapshotEncoder, SnapshotHeader, SnapshotParts, SnapshotSeq};
pub use state::{Occupancy, PedFlags, PedState, SEAT_COUNT, VehicleFlags, VehicleState};
pub use update::{
    AckWindow, InputFrame, StateUpdateDecoder, StateUpdateEncoder, StateUpdateHeader,
};
pub use version::{
    BUILD_DATA_SCHEMA, DEFAULT_PORT, Incompatible, PINNED_BITCODE, PINNED_BITCODE_WIRE, PROTOCOL,
    ProtocolVersion, alpn, check_compatible, decode_version, encode_version,
};
