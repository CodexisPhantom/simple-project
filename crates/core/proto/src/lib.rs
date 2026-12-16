//! Wire protocol: message types, the protocol version and bit-packing.
//!
//! # Owns
//! Wire messages, the protocol version, quantized bit-packed encoding (D16), and the
//! per-client entity handle table ([`EntityHandle`], [`HandleTable`]).
//!
//! # Must not
//! Perform I/O or own a transport; that is `sixm-net`.
//! Know game types or native ids.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` (shared ids: [`sixm_common::EntityId`] keys the handle table).
//!
//! # Entry points
//! [`EntityHandle`], [`HandleTable`], [`HandleTableError`] and [`MAX_HANDLES`] (module `handle`).
#![forbid(unsafe_code)]

pub mod handle;

pub use handle::{EntityHandle, HandleTable, HandleTableError, MAX_HANDLES};
