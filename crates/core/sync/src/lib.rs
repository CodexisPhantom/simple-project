//! Sync: ownership, interest management, snapshots and deltas, interpolation.
//!
//! # Owns
//! Entity ownership, interest management, snapshot and delta production, interpolation (D6). So
//! far: the snapshot a server sends to one client, against the last one it acked.
//!
//! # Must not
//! Perform I/O or own the transport; that is `sixm-net`.
//! Call game natives; that is `sixm-gta6`, reached through `sixm-game-api`.
//! Store the world; that is `sixm-world`.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-world` for the columns a snapshot reads, `sixm-proto` for the wire and its handles,
//! `sixm-common` for ids and ticks.
//!
//! # Entry points
//! [`SnapshotBuilder`], [`View`] and [`SnapshotStats`] (module `snapshot`); [`BaselineRing`]
//! (module `baseline`); [`EntityState`] and [`Occupants`] (module `state`); [`SnapshotConfig`]
//! (module `config`).
#![forbid(unsafe_code)]

pub mod baseline;
pub mod config;
pub mod snapshot;
pub mod state;

pub use baseline::BaselineRing;
pub use config::SnapshotConfig;
pub use snapshot::{Sent, SnapshotBuilder, SnapshotStats, View};
pub use state::{EntityState, Occupants};
