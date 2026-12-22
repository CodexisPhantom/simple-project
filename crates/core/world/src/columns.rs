//! Read access to the [`World`] columns.
//!
//! Every field is readable per entity, through a handle whose generation is checked, and as a
//! whole contiguous column for the passes that walk every slot. A column also holds the last
//! values of free slots: walk [`World::entities`] to know which ones are live.

use sixm_common::{ClientId, EntityId, Tick};

use crate::entity::{EntityKind, MovementState, Owner, Ownership, Seat};
use crate::store::World;

impl World {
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

    /// The entity's yaw, pitch and roll in radians; a ped only uses yaw.
    pub fn rotation(&self, id: EntityId) -> Option<[f32; 3]> {
        self.live_index(id).map(|index| self.rotations[index])
    }

    /// The entity's speed in metres per second.
    pub fn speed(&self, id: EntityId) -> Option<f32> {
        self.live_index(id).map(|index| self.speeds[index])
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

    /// Where the entity stands in the ownership cycle.
    pub fn ownership(&self, id: EntityId) -> Option<Ownership> {
        self.live_index(id).map(|index| self.ownerships[index])
    }

    /// The player whose ped this is; `None` also when the handle is stale.
    pub fn player(&self, id: EntityId) -> Option<ClientId> {
        self.live_index(id).and_then(|index| self.players[index])
    }

    /// The live vehicle the entity sits in; `None` also when the handle is stale.
    pub fn attached_to(&self, id: EntityId) -> Option<EntityId> {
        self.live_index(id)
            .and_then(|index| self.attachments[index])
            .filter(|&vehicle| self.is_live(vehicle))
    }

    /// The seat the entity takes in the vehicle it sits in.
    pub fn seat(&self, id: EntityId) -> Option<Seat> {
        self.attached_to(id)?;
        self.live_index(id).and_then(|index| self.seats[index])
    }

    /// The tick of the last update applied to the entity, or the tick it was spawned on.
    pub fn last_update_tick(&self, id: EntityId) -> Option<Tick> {
        self.live_index(id)
            .map(|index| self.last_update_ticks[index])
    }

    /// The entity's validation violation count.
    pub fn violations(&self, id: EntityId) -> Option<u8> {
        self.live_index(id).map(|index| self.violations[index])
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

    /// The contiguous rotation column, one entry per slot.
    pub fn rotation_column(&self) -> &[[f32; 3]] {
        &self.rotations
    }

    /// The contiguous speed column, one entry per slot.
    pub fn speed_column(&self) -> &[f32] {
        &self.speeds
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

    /// The contiguous ownership-state column, one entry per slot.
    pub fn ownership_column(&self) -> &[Ownership] {
        &self.ownerships
    }

    /// The contiguous player column, one entry per slot.
    pub fn player_column(&self) -> &[Option<ClientId>] {
        &self.players
    }

    /// The contiguous vehicle-attachment column, one entry per slot.
    ///
    /// Unlike [`World::attached_to`], an entry may name a vehicle that is gone.
    pub fn attached_to_column(&self) -> &[Option<EntityId>] {
        &self.attachments
    }

    /// The contiguous seat column, one entry per slot.
    pub fn seat_column(&self) -> &[Option<Seat>] {
        &self.seats
    }

    /// The contiguous last-update-tick column, one entry per slot.
    pub fn last_update_tick_column(&self) -> &[Tick] {
        &self.last_update_ticks
    }

    /// The contiguous violation-count column, one entry per slot.
    pub fn violations_column(&self) -> &[u8] {
        &self.violations
    }
}
