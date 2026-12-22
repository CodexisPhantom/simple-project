//! Server world state: structure-of-arrays columns with generational ids.
//!
//! # Owns
//! The authoritative world's data-oriented state (D15): one contiguous column per field, a free
//! list with generation bumping on reuse, stale-handle detection, the server-only spawn and
//! despawn paths, the one write path for a validated update, the spatial grid that answers "the
//! nearest N of this kind", the per-player record, and the digest that compares two runs. Iteration is by slot index in index order, never over a hash map, so a snapshot
//! never depends on insertion or removal order ([observability.md §7.5]).
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Depend on any workspace crate other than `sixm-common`.
//! Use an ECS framework (D15).
//! Decide ownership, seats or whether an update is plausible: `sixm-sync` does, this crate stores.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` for its ids ([`sixm_common::EntityId`], [`sixm_common::ClientId`],
//! [`sixm_common::SessionId`]) and [`sixm_common::Tick`].
//!
//! # Entry points
//! [`World`], [`StateClaim`], [`Applied`] and [`MAX_ENTITIES`] (module `store`);
//! [`WorldTick`], [`PendingUpdate`] and [`TickStats`] (module `tick`); [`SpatialGrid`] and
//! [`Neighbor`] (module `grid`); [`WorldDigest`] and [`first_divergence`] (module `digest`); [`PlayerRecord`] and [`Focus`] (module `player`); [`EntityKind`],
//! [`MovementState`], [`Owner`], [`Ownership`] and [`Seat`] (module `entity`); [`Error`] and [`Result`] (module `error`).
//!
//! [observability.md §7.5]: ../../../../docs/plan/observability.md#75-replay-and-determinism
#![forbid(unsafe_code)]

mod columns;
pub mod digest;
pub mod entity;
pub mod error;
pub mod grid;
pub mod player;
pub mod store;
pub mod tick;

pub use digest::{Divergence, WorldDigest, first_divergence};
pub use entity::{EntityKind, MovementState, Owner, Ownership, Seat};
pub use error::{Error, Result};
pub use grid::{DEFAULT_CELL_SIZE_M, Neighbor, SpatialGrid};
pub use player::{Focus, PlayerRecord};
pub use store::{Applied, MAX_ENTITIES, StateClaim, World};
pub use tick::{PendingUpdate, TickStats, WorldTick};
