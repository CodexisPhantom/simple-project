//! Sync: ownership, interest management, snapshots and deltas, interpolation.
//!
//! # Owns
//! Entity ownership, interest management, snapshot and delta production, interpolation (D6). So
//! far: which entities may be created, who owns each one and sits where, which updates of an owner
//! are believed, which entities a client is told about, the snapshot it is sent, against the last
//! one it acked, the time of day and weather of each bucket, and where a client shows what others
//! simulate.
//!
//! # Must not
//! Perform I/O or own the transport; that is `sixm-net`.
//! Call game natives; that is `sixm-gta6`, reached through `sixm-game-api`.
//! Store the world; that is `sixm-world`.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-world` for the columns a snapshot reads, `sixm-proto` for the wire and its handles,
//! `sixm-common` for ids and ticks, `sixm-telemetry` for the counters of rejected updates and of
//! creations.
//!
//! # Entry points
//! [`Players`] and [`Outflow`] (module `players`), which runs all the others for the players of a
//! server;
//! [`Replica`] and [`Known`] (module `replica`), what a client knows of that server;
//! [`InterpolationBuffer`] and [`InterpolationClock`] (module `interpolation`), where and when it
//! shows that; [`TickClock`] and [`TickTime`] (module `clock`), the time of the server;
//! [`OwnershipTable`], [`Notice`], [`simulator`], [`spawn_ped`] and [`seat_position`] (module
//! `ownership`);
//! [`Intake`] and [`Screened`] (module `intake`);
//! [`Creator`], [`Creation`] and [`ModelList`] (module `create`); [`Environment`] (module `environment`);
//! [`Validator`], [`Update`] and [`Verdict`] (module `validate`); [`InterestSet`]
//! and [`InterestDiff`] (module `interest`);
//! [`SnapshotBuilder`], [`View`] and [`SnapshotStats`] (module `snapshot`); [`BaselineRing`]
//! (module `baseline`); [`BandwidthBudget`] (module `budget`); [`EntityState`] and [`Occupants`] (module `state`); [`SnapshotConfig`],
//! [`InterestConfig`], [`CreateConfig`], [`EnvironmentConfig`],
//! [`OwnershipConfig`], [`PlayersConfig`] and [`Limits`] (module `config`).
#![forbid(unsafe_code)]

pub mod baseline;
pub mod budget;
pub mod clock;
pub mod config;
pub mod create;
pub mod environment;
pub mod intake;
pub mod interest;
pub mod interpolation;
pub mod ownership;
pub mod players;
pub mod replica;
pub mod snapshot;
pub mod state;
pub mod validate;

pub use baseline::BaselineRing;
pub use budget::BandwidthBudget;
pub use clock::{TickClock, TickTime};
pub use config::{
    CreateConfig, EnvironmentConfig, InterestConfig, Limits, OwnershipConfig, PlayersConfig,
    SnapshotConfig,
};
pub use create::{Creation, Creator, ModelList, kind_from_wire};
pub use environment::Environment;
pub use intake::{Intake, Screened};
pub use interest::{InterestDiff, InterestSet};
pub use interpolation::{InterpolationBuffer, InterpolationClock, Rates, Shown, Source, between};
pub use ownership::{Notice, OwnershipTable, seat_position, simulator, spawn_ped};
pub use players::{Outflow, Players};
pub use replica::{Known, Received, Replica};
pub use snapshot::{Sent, SnapshotBuilder, SnapshotStats, View};
pub use state::{EntityState, Occupants, States};
pub use validate::{RejectReason, Update, Validator, Verdict};
