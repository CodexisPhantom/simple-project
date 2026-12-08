//! Transport, sessions and handshake.
//!
//! # Owns
//! QUIC through `quinn` behind an interface that can be replaced, sessions and the handshake (D16).
//!
//! # Must not
//! Define the wire message layout; that is `sixm-proto`.
//! Know the game or the world.
//! Use `unsafe`.
//!
//! # Depends on
//! Planned: `sixm-proto`, `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
