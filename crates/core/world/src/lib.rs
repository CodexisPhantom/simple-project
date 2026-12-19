//! Server world state: structure-of-arrays columns with generational ids.
//!
//! # Owns
//! The authoritative world's data-oriented state (D15): one contiguous column per field, a free
//! list with generation bumping on reuse, stale-handle detection, and the server-only spawn and
//! despawn paths. Iteration is by slot index in index order, never over a hash map, so a snapshot
//! never depends on insertion or removal order ([observability.md §7.5]).
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Depend on any workspace crate other than `sixm-common`.
//! Use an ECS framework (D15).
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` for [`sixm_common::EntityId`], [`sixm_common::ClientId`] and [`sixm_common::Tick`].
//!
//! # Entry points
//! [`World`], [`StateClaim`], [`Applied`] and [`MAX_ENTITIES`] (module `store`); [`EntityKind`],
//! [`MovementState`] and [`Owner`] (module `entity`); [`Error`] and [`Result`] (module `error`).
//!
//! [observability.md §7.5]: ../../../../docs/plan/observability.md#75-replay-and-determinism
#![forbid(unsafe_code)]

pub mod entity;
pub mod error;
pub mod store;

pub use entity::{EntityKind, MovementState, Owner};
pub use error::{Error, Result};
pub use store::{Applied, MAX_ENTITIES, StateClaim, World};
