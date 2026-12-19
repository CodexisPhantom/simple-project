//! The structure-of-arrays world store.
//!
//! [`World`] keeps one contiguous `Vec` per field, indexed by the entity's slot index. Every
//! column reserves `MAX_ENTITIES + SPARE_SLOTS` slots in [`World::new`], so spawning up to the
//! hard entity cap — including a spawn mid-tick — writes into spare capacity instead of
//! reallocating a column. Slots are index-stable: a despawned slot is not removed from the
//! columns, it goes on the free list and its next allocation bumps the generation; lookups
//! validate the handle's generation before touching the columns.

use sixm_common::{EntityId, Tick};

use crate::entity::{EntityKind, EntitySlots, MovementState, Owner};
use crate::error::{Error, Result};

/// Hard cap on live entities (networking.md §3: capacity 2 048).
pub const MAX_ENTITIES: usize = 2_048;

/// Spare slots reserved beyond [`MAX_ENTITIES`] so a retired index does not immediately force
/// a column reallocation on the next spawn.
const SPARE_SLOTS: usize = 64;

/// One validated update to apply to a live entity.
///
/// Each field is optional so a record that carries a subset of the columns (the wire's mask
/// form, networking.md §5.3) only writes the fields it actually contains.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateClaim {
    /// New absolute position in metres, when present.
    pub position: Option<[f32; 3]>,
    /// New heading in radians, when present.
    pub heading: Option<f32>,
    /// New velocity in metres per second, when present.
    pub velocity: Option<[f32; 3]>,
    /// New movement state, when present.
    pub movement: Option<MovementState>,
    /// New cosmetic health value (0–255), when present.
    pub health: Option<u8>,
    /// New kind-specific flag bits, when present.
    pub flags: Option<u8>,
}

/// Confirmation that [`World::apply`] wrote a claim to a live entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The entity the update was applied to.
    pub entity: EntityId,
    /// The tick the applied update carried.
    pub tick: Tick,
}

/// The authoritative server world: generational handles over structure-of-arrays columns.
#[derive(Debug)]
pub struct World {
    entities: EntitySlots,
    kinds: Vec<EntityKind>,
    models: Vec<u64>,
    positions: Vec<[f32; 3]>,
    headings: Vec<f32>,
    velocities: Vec<[f32; 3]>,
    movements: Vec<MovementState>,
    healths: Vec<u8>,
    flags: Vec<u8>,
    owners: Vec<Owner>,
    buckets: Vec<u16>,
}

impl World {
    /// Creates an empty world with every column preallocated to the hard entity cap plus spare
    /// slots, so a spawn during a tick does not reallocate.
    pub fn new() -> Self {
        let capacity = MAX_ENTITIES + SPARE_SLOTS;
        Self {
            entities: EntitySlots::with_capacity(capacity),
            kinds: Vec::with_capacity(capacity),
            models: Vec::with_capacity(capacity),
            positions: Vec::with_capacity(capacity),
            headings: Vec::with_capacity(capacity),
            velocities: Vec::with_capacity(capacity),
            movements: Vec::with_capacity(capacity),
            healths: Vec::with_capacity(capacity),
            flags: Vec::with_capacity(capacity),
            owners: Vec::with_capacity(capacity),
            buckets: Vec::with_capacity(capacity),
        }
    }

    /// Server-authoritative entity creation (networking.md §7.6).
    ///
    /// Fails with [`Error::Capacity`] once [`MAX_ENTITIES`] entities are live; the caller checks
    /// model allowlists and positional bounds before calling this. The new entity starts at
    /// [`MovementState::Idle`], zero velocity, full health and owned by [`Owner::Server`].
    pub fn spawn(
        &mut self,
        kind: EntityKind,
        model: u64,
        position: [f32; 3],
        heading: f32,
        bucket: u16,
    ) -> Result<EntityId> {
        if self.entities.live_count() >= MAX_ENTITIES {
            return Err(Error::Capacity {
                capacity: MAX_ENTITIES,
            });
        }

        let id = self.entities.allocate()?;
        let index = id.index() as usize;
        if index == self.kinds.len() {
            self.kinds.push(kind);
            self.models.push(model);
            self.positions.push(position);
            self.headings.push(heading);
            self.velocities.push([0.0; 3]);
            self.movements.push(MovementState::Idle);
            self.healths.push(u8::MAX);
            self.flags.push(0);
            self.owners.push(Owner::Server);
            self.buckets.push(bucket);
        } else {
            debug_assert!(index < self.kinds.len(), "slot table and columns diverge");
            self.kinds[index] = kind;
            self.models[index] = model;
            self.positions[index] = position;
            self.headings[index] = heading;
            self.velocities[index] = [0.0; 3];
            self.movements[index] = MovementState::Idle;
            self.healths[index] = u8::MAX;
            self.flags[index] = 0;
            self.owners[index] = Owner::Server;
            self.buckets[index] = bucket;
        }
        Ok(id)
    }

    /// Despawns a live entity. Returns `false` when the handle is unknown, already despawned or
    /// stale, leaving the world unchanged.
    pub fn despawn(&mut self, id: EntityId) -> bool {
        self.entities.release(id)
    }

    /// Applies a validated update to a live entity.
    ///
    /// The handle is resolved before any column is touched, so a stale or unknown handle
    /// returns [`Error::NoSuchEntity`] with no partial write.
    pub fn apply(&mut self, id: EntityId, claim: &StateClaim, tick: Tick) -> Result<Applied> {
        let index = self
            .live_index(id)
            .ok_or(Error::NoSuchEntity { entity: id })?;

        if let Some(position) = claim.position {
            self.positions[index] = position;
        }
        if let Some(heading) = claim.heading {
            self.headings[index] = heading;
        }
        if let Some(velocity) = claim.velocity {
            self.velocities[index] = velocity;
        }
        if let Some(movement) = claim.movement {
            self.movements[index] = movement;
        }
        if let Some(health) = claim.health {
            self.healths[index] = health;
        }
        if let Some(flags) = claim.flags {
            self.flags[index] = flags;
        }

        Ok(Applied { entity: id, tick })
    }

    /// Whether `id` is a live handle with the slot's current generation.
    pub fn is_live(&self, id: EntityId) -> bool {
        self.entities.is_live(id)
    }

    /// Live handles in slot-index order, never hash-map or insertion order.
    pub fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.entities.live_ids()
    }

    /// Live entity count.
    pub fn live_count(&self) -> usize {
        self.entities.live_count()
    }

    /// Free-list length; each entry is a released index waiting for reuse.
    pub fn free_count(&self) -> usize {
        self.entities.free_count()
    }

    /// Number of indices retired because their generation would have wrapped.
    pub fn retired_count(&self) -> usize {
        self.entities.retired_count()
    }

    /// Number of slots ever opened (live, free and retired), i.e. each column's length.
    pub fn slot_count(&self) -> usize {
        self.entities.slot_count()
    }

    /// The entity kind.
    pub fn kind(&self, id: EntityId) -> Option<EntityKind> {
        self.live_index(id).map(|index| self.kinds[index])
    }

    /// The spawn-time model id.
    pub fn model(&self, id: EntityId) -> Option<u64> {
        self.live_index(id).map(|index| self.models[index])
    }

    /// The entity's absolute position in metres.
    pub fn position(&self, id: EntityId) -> Option<[f32; 3]> {
        self.live_index(id).map(|index| self.positions[index])
    }

    /// The entity's heading in radians.
    pub fn heading(&self, id: EntityId) -> Option<f32> {
        self.live_index(id).map(|index| self.headings[index])
    }

    /// The entity's velocity in metres per second.
    pub fn velocity(&self, id: EntityId) -> Option<[f32; 3]> {
        self.live_index(id).map(|index| self.velocities[index])
    }

    /// The entity's movement state.
    pub fn movement(&self, id: EntityId) -> Option<MovementState> {
        self.live_index(id).map(|index| self.movements[index])
    }

    /// The entity's cosmetic health value (0–255).
    pub fn health(&self, id: EntityId) -> Option<u8> {
        self.live_index(id).map(|index| self.healths[index])
    }

    /// The entity's kind-specific flag bits.
    pub fn flags(&self, id: EntityId) -> Option<u8> {
        self.live_index(id).map(|index| self.flags[index])
    }

    /// The entity's simulating owner.
    pub fn owner(&self, id: EntityId) -> Option<Owner> {
        self.live_index(id).map(|index| self.owners[index])
    }

    /// The entity's routing bucket.
    pub fn bucket(&self, id: EntityId) -> Option<u16> {
        self.live_index(id).map(|index| self.buckets[index])
    }

    /// The contiguous generation column, one entry per slot.
    pub fn generation_column(&self) -> &[u16] {
        self.entities.generation_column()
    }

    /// The contiguous kind column, one entry per slot.
    pub fn kind_column(&self) -> &[EntityKind] {
        &self.kinds
    }

    /// The contiguous model column, one entry per slot.
    pub fn model_column(&self) -> &[u64] {
        &self.models
    }

    /// The contiguous position column, one entry per slot.
    pub fn position_column(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// The contiguous heading column, one entry per slot.
    pub fn heading_column(&self) -> &[f32] {
        &self.headings
    }

    /// The contiguous velocity column, one entry per slot.
    pub fn velocity_column(&self) -> &[[f32; 3]] {
        &self.velocities
    }

    /// The contiguous movement-state column, one entry per slot.
    pub fn movement_column(&self) -> &[MovementState] {
        &self.movements
    }

    /// The contiguous health column, one entry per slot.
    pub fn health_column(&self) -> &[u8] {
        &self.healths
    }

    /// The contiguous flags column, one entry per slot.
    pub fn flags_column(&self) -> &[u8] {
        &self.flags
    }

    /// The contiguous owner column, one entry per slot.
    pub fn owner_column(&self) -> &[Owner] {
        &self.owners
    }

    /// The contiguous routing-bucket column, one entry per slot.
    pub fn bucket_column(&self) -> &[u16] {
        &self.buckets
    }

    fn live_index(&self, id: EntityId) -> Option<usize> {
        self.entities.is_live(id).then(|| id.index() as usize)
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}
