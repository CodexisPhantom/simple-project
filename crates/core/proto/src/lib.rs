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
//! Planned: `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
