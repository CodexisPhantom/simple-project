//! Sync: ownership, interest management, snapshots and deltas, interpolation.
//!
//! # Owns
//! Entity ownership, interest management, snapshot and delta production, interpolation (D6).
//!
//! # Must not
//! Perform I/O or own the transport; that is `sixm-net`.
//! Call game natives; that is `sixm-gta6`, reached through `sixm-game-api`.
//! Use `unsafe`.
//!
//! # Depends on
//! Planned: `sixm-net`, `sixm-proto`, `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
