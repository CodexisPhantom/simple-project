//! The structure-of-arrays world store.
//!
//! [`World`] keeps one contiguous `Vec` per field, indexed by the entity's slot index. Every
//! column reserves `MAX_ENTITIES + SPARE_SLOTS` slots in [`World::new`], so spawning up to the
//! hard entity cap — including a spawn mid-tick — writes into spare capacity instead of
//! reallocating a column. Slots are index-stable: a despawned slot is not removed from the
//! columns, it goes on the free list and its next allocation bumps the generation; lookups
//! validate the handle's generation before touching the columns.

use sixm_common::{ClientId, EntityId, Tick};

use crate::entity::{EntityKind, EntitySlots, MovementState, Owner, Ownership, Seat};
use crate::error::{Error, Result};
use crate::grid::{DEFAULT_CELL_SIZE_M, SpatialGrid};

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
    /// New yaw, pitch and roll in radians, when present; a ped only uses yaw.
    pub rotation: Option<[f32; 3]>,
    /// New velocity in metres per second, when present.
    pub velocity: Option<[f32; 3]>,
    /// New speed in metres per second, when present.
    pub speed: Option<f32>,
    /// New movement state, when present.
    pub movement: Option<MovementState>,
    /// New cosmetic health value (0–255), when present.
    pub health: Option<u8>,
    /// New kind-specific flag bits, when present.
    pub flags: Option<u8>,
}

impl StateClaim {
    /// Refuses NaN and infinities, which would poison every later distance check.
    fn check_finite(&self) -> Result<()> {
        finite("position", self.position.as_ref().map_or(&[], |v| &v[..]))?;
        finite("rotation", self.rotation.as_ref().map_or(&[], |v| &v[..]))?;
        finite("velocity", self.velocity.as_ref().map_or(&[], |v| &v[..]))?;
        finite("speed", self.speed.as_slice())
    }
}

fn finite(field: &'static str, values: &[f32]) -> Result<()> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(Error::NotFinite { field })
    }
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
    now: Tick,
    pub(crate) entities: EntitySlots,
    grid: SpatialGrid,
    pub(crate) kinds: Vec<EntityKind>,
    pub(crate) models: Vec<u64>,
    pub(crate) positions: Vec<[f32; 3]>,
    pub(crate) velocities: Vec<[f32; 3]>,
    pub(crate) rotations: Vec<[f32; 3]>,
    pub(crate) speeds: Vec<f32>,
    pub(crate) movements: Vec<MovementState>,
    pub(crate) healths: Vec<u8>,
    pub(crate) flags: Vec<u8>,
    pub(crate) owners: Vec<Owner>,
    pub(crate) ownerships: Vec<Ownership>,
    pub(crate) players: Vec<Option<ClientId>>,
    pub(crate) attachments: Vec<Option<EntityId>>,
    pub(crate) seats: Vec<Option<Seat>>,
    pub(crate) buckets: Vec<u16>,
    pub(crate) last_update_ticks: Vec<Tick>,
    pub(crate) violations: Vec<u8>,
}

impl World {
    /// Creates an empty world with every column preallocated to the hard entity cap plus spare
    /// slots, so a spawn during a tick does not reallocate.
    pub fn new() -> Self {
        let capacity = MAX_ENTITIES + SPARE_SLOTS;
        Self {
            now: Tick(0),
            entities: EntitySlots::with_capacity(capacity),
            grid: SpatialGrid::new(DEFAULT_CELL_SIZE_M, capacity),
            kinds: Vec::with_capacity(capacity),
            models: Vec::with_capacity(capacity),
            positions: Vec::with_capacity(capacity),
            velocities: Vec::with_capacity(capacity),
            rotations: Vec::with_capacity(capacity),
            speeds: Vec::with_capacity(capacity),
            movements: Vec::with_capacity(capacity),
            healths: Vec::with_capacity(capacity),
            flags: Vec::with_capacity(capacity),
            owners: Vec::with_capacity(capacity),
            ownerships: Vec::with_capacity(capacity),
            players: Vec::with_capacity(capacity),
            attachments: Vec::with_capacity(capacity),
            seats: Vec::with_capacity(capacity),
            buckets: Vec::with_capacity(capacity),
            last_update_ticks: Vec::with_capacity(capacity),
            violations: Vec::with_capacity(capacity),
        }
    }

    /// Server-authoritative entity creation (networking.md §7.6).
    ///
    /// Fails with [`Error::Capacity`] once [`MAX_ENTITIES`] entities are live; the caller checks
    /// model allowlists and positional bounds before calling this. The new entity starts at
    /// [`MovementState::Idle`], zero velocity, full health, held by [`Owner::Server`], and its
    /// last update is the current tick.
    pub fn spawn(
        &mut self,
        kind: EntityKind,
        model: u64,
        position: [f32; 3],
        heading: f32,
        bucket: u16,
    ) -> Result<EntityId> {
        finite("position", &position)?;
        finite("heading", &[heading])?;
        if self.entities.live_count() >= MAX_ENTITIES {
            return Err(Error::Capacity {
                capacity: MAX_ENTITIES,
            });
        }

        let id = self.entities.allocate()?;
        let index = id.index() as usize;
        if index == self.kinds.len() {
            self.open_slot();
        }
        self.kinds[index] = kind;
        self.models[index] = model;
        self.positions[index] = position;
        self.velocities[index] = [0.0; 3];
        self.rotations[index] = [heading, 0.0, 0.0];
        self.speeds[index] = 0.0;
        self.movements[index] = MovementState::Idle;
        self.healths[index] = u8::MAX;
        self.flags[index] = 0;
        self.owners[index] = Owner::Server;
        self.ownerships[index] = Ownership::Held;
        self.players[index] = None;
        self.attachments[index] = None;
        self.seats[index] = None;
        self.buckets[index] = bucket;
        self.last_update_ticks[index] = self.now;
        self.violations[index] = 0;
        self.grid.insert(id, kind, position);
        Ok(id)
    }

    /// Lengthens every column by one slot; the caller fills it.
    fn open_slot(&mut self) {
        self.kinds.push(EntityKind::Ped);
        self.models.push(0);
        self.positions.push([0.0; 3]);
        self.velocities.push([0.0; 3]);
        self.rotations.push([0.0; 3]);
        self.speeds.push(0.0);
        self.movements.push(MovementState::Idle);
        self.healths.push(u8::MAX);
        self.flags.push(0);
        self.owners.push(Owner::Server);
        self.ownerships.push(Ownership::Held);
        self.players.push(None);
        self.attachments.push(None);
        self.seats.push(None);
        self.buckets.push(0);
        self.last_update_ticks.push(self.now);
        self.violations.push(0);
    }

    /// Despawns a live entity. Returns `false` when the handle is unknown, already despawned or
    /// stale, leaving the world unchanged.
    pub fn despawn(&mut self, id: EntityId) -> bool {
        self.grid.remove(id);
        self.entities.release(id)
    }

    /// Applies a validated update to a live entity.
    ///
    /// The handle and the claim are checked before any column is touched, so a stale handle
    /// ([`Error::NoSuchEntity`]) or a NaN ([`Error::NotFinite`]) never leaves a partial write.
    /// Whether the claim is *plausible* is `sixm-sync`'s decision, taken before this call. Kind,
    /// model, ownership and seats are not part of a claim, so no update can change them.
    pub fn apply(&mut self, id: EntityId, claim: &StateClaim, tick: Tick) -> Result<Applied> {
        let index = self.require(id)?;
        claim.check_finite()?;

        if let Some(position) = claim.position {
            self.positions[index] = position;
            self.grid.insert(id, self.kinds[index], position);
        }
        if let Some(rotation) = claim.rotation {
            self.rotations[index] = rotation;
        }
        if let Some(velocity) = claim.velocity {
            self.velocities[index] = velocity;
        }
        if let Some(speed) = claim.speed {
            self.speeds[index] = speed;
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
        self.last_update_ticks[index] = tick;

        Ok(Applied { entity: id, tick })
    }

    /// Records who simulates an entity and where it stands in the ownership cycle.
    pub fn set_ownership(&mut self, id: EntityId, owner: Owner, state: Ownership) -> Result<()> {
        let index = self.require(id)?;
        self.owners[index] = owner;
        self.ownerships[index] = state;
        Ok(())
    }

    /// Marks an entity as the ped of a player, or of nobody.
    pub fn set_player(&mut self, id: EntityId, player: Option<ClientId>) -> Result<()> {
        let index = self.require(id)?;
        self.players[index] = player;
        Ok(())
    }

    /// Moves an entity to another routing bucket. What it is attached to stays where it is.
    pub fn set_bucket(&mut self, id: EntityId, bucket: u16) -> Result<()> {
        let index = self.require(id)?;
        self.buckets[index] = bucket;
        Ok(())
    }

    /// Seats an entity in a live vehicle. Occupancy rules are the caller's.
    pub fn attach(&mut self, id: EntityId, vehicle: EntityId, seat: Seat) -> Result<()> {
        let index = self.require(id)?;
        self.require(vehicle)?;
        self.attachments[index] = Some(vehicle);
        self.seats[index] = Some(seat);
        Ok(())
    }

    /// Takes an entity out of whatever vehicle it sits in.
    pub fn detach(&mut self, id: EntityId) -> Result<()> {
        let index = self.require(id)?;
        self.attachments[index] = None;
        self.seats[index] = None;
        Ok(())
    }

    /// Stores an entity's validation violation count.
    pub fn set_violations(&mut self, id: EntityId, count: u8) -> Result<()> {
        let index = self.require(id)?;
        self.violations[index] = count;
        Ok(())
    }

    /// The tick being simulated.
    pub fn now(&self) -> Tick {
        self.now
    }

    pub(crate) fn set_now(&mut self, now: Tick) {
        self.now = now;
    }

    /// The spatial index over every live entity. Spawn, despawn and apply keep it current.
    pub fn grid(&self) -> &SpatialGrid {
        &self.grid
    }

    /// Derives the spatial index again from the columns.
    pub fn rebuild_grid(&mut self) {
        self.grid.clear();
        for id in self.entities.live_ids() {
            let index = id.index() as usize;
            self.grid
                .insert(id, self.kinds[index], self.positions[index]);
        }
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

    pub(crate) fn live_index(&self, id: EntityId) -> Option<usize> {
        self.entities.is_live(id).then(|| id.index() as usize)
    }

    fn require(&self, id: EntityId) -> Result<usize> {
        self.live_index(id)
            .ok_or(Error::NoSuchEntity { entity: id })
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}
