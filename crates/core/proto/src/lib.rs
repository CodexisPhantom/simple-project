//! Wire protocol: message types, the protocol version and bit-packing.
//!
//! # Owns
//! Wire messages, the protocol version, and quantized bit-packed encoding (D16).
//!
//! # Must not
//! Perform I/O or own a transport; that is `sixm-net`.
//! Know game types or native ids.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` only: the shared ids the wire names.
//!
//! # Entry points
//! `EntityHandle`, `HandleTable`, `HandleError` and `MAX_LIVE_HANDLES`
//! (module `handle`).
#![forbid(unsafe_code)]

pub mod handle;

pub use handle::{EntityHandle, HandleError, HandleTable, MAX_LIVE_HANDLES};
