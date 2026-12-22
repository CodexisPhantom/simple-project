//! Sync: ownership, interest management, snapshots and deltas, interpolation.
//!
//! # Owns
//! Entity ownership, interest management, snapshot and delta production, interpolation (D6). So
//! far: who owns each entity and sits where, which updates of an owner are believed, which
//! entities a client is told about, and the snapshot it is sent, against the last one it acked.
//!
//! # Must not
//! Perform I/O or own the transport; that is `sixm-net`.
//! Call game natives; that is `sixm-gta6`, reached through `sixm-game-api`.
//! Store the world; that is `sixm-world`.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-world` for the columns a snapshot reads, `sixm-proto` for the wire and its handles,
//! `sixm-common` for ids and ticks, `sixm-telemetry` for the counter of rejected updates.
//!
//! # Entry points
//! [`OwnershipTable`], [`Notice`], [`simulator`] and [`spawn_ped`] (module `ownership`);
//! [`Intake`] and [`Screened`] (module `intake`);
//! [`Validator`], [`Update`] and [`Verdict`] (module `validate`); [`InterestSet`]
//! and [`InterestDiff`] (module `interest`);
//! [`SnapshotBuilder`], [`View`] and [`SnapshotStats`] (module `snapshot`); [`BaselineRing`]
//! (module `baseline`); [`EntityState`] and [`Occupants`] (module `state`); [`SnapshotConfig`],
//! [`InterestConfig`], [`OwnershipConfig`] and [`Limits`] (module `config`).
#![forbid(unsafe_code)]

pub mod baseline;
pub mod config;
pub mod intake;
pub mod interest;
pub mod ownership;
pub mod snapshot;
pub mod state;
pub mod validate;

pub use baseline::BaselineRing;
pub use config::{InterestConfig, Limits, OwnershipConfig, SnapshotConfig};
pub use intake::{Intake, Screened};
pub use interest::{InterestDiff, InterestSet};
pub use ownership::{Notice, OwnershipTable, simulator, spawn_ped};
pub use snapshot::{Sent, SnapshotBuilder, SnapshotStats, View};
pub use state::{EntityState, Occupants};
pub use validate::{RejectReason, Update, Validator, Verdict};
