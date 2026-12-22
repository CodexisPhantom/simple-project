//! Entity identity: kinds, generations and the free list that reuses slots.
//!
//! An [`EntityId`] is a 20-bit slot index plus a 12-bit generation. A fresh slot starts at
//! generation 0; releasing a slot puts it on the free list, and the next allocation from that
//! slot bumps its generation before handing out the new handle. A handle whose generation no
//! longer matches its slot therefore resolves to nothing. Once every generation of a slot has
//! been used (`MAX_GENERATION`), the next reuse would make an old handle name a live entity
//! again, so that index is retired instead of returned to the free list.

use sixm_common::{ClientId, EntityId, Tick};

use crate::error::{Error, Result};

/// The last 12-bit generation value an index can carry.
const MAX_GENERATION: u16 = (1u16 << EntityId::GENERATION_BITS) - 1;

/// What kind of thing an entity is.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntityKind {
    /// A pedestrian.
    Ped,
    /// A vehicle.
    Vehicle,
}

/// How an entity is moving (networking.md §5.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MovementState {
    /// Standing still.
    #[default]
    Idle,
    /// Walking.
    Walk,
    /// Jogging.
    Run,
    /// Running flat out.
    Sprint,
    /// Ascending from a jump.
    Jump,
    /// Falling.
    Fall,
    /// Landing from a fall.
    Land,
    /// Climbing.
    Climb,
    /// Swimming.
    Swim,
    /// Entering a vehicle.
    EnterVehicle,
    /// Seated in a vehicle.
    InVehicle,
    /// Dead.
    Dead,
}

impl MovementState {
    /// Every state, in wire order.
    pub const ALL: [Self; 12] = [
        Self::Idle,
        Self::Walk,
        Self::Run,
        Self::Sprint,
        Self::Jump,
        Self::Fall,
        Self::Land,
        Self::Climb,
        Self::Swim,
        Self::EnterVehicle,
        Self::InVehicle,
        Self::Dead,
    ];
}

/// Who simulates an entity (networking.md §7.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Owner {
    /// The server simulates the entity.
    #[default]
    Server,
    /// The named client owns and simulates the entity.
    Client(ClientId),
}

/// Where an entity stands in the ownership cycle (networking.md §7.1).
///
/// The holder itself is the [`Owner`] column: repeating it here would let the two disagree and
/// would grow this column from 8 to 12 bytes. This crate stores the state; `sixm-sync` decides it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ownership {
    /// Nobody simulates the entity and any client may claim it.
    #[default]
    Free,
    /// The entity's [`Owner`] simulates it.
    Held,
    /// The entity's [`Owner`] is handing it over.
    Transferring {
        /// The client receiving the entity.
        to: ClientId,
        /// The tick the transfer was granted on.
        tick: Tick,
    },
    /// The server took the entity back and holds its displayed state.
    Frozen {
        /// The first tick on which the freeze is over.
        until: Tick,
        /// Whether the freeze follows a violation by the previous owner.
        wronged: bool,
    },
}

/// A seat of a vehicle (networking.md §7.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seat {
    /// The driver, who owns the vehicle.
    Driver,
    /// The front passenger.
    FrontRight,
    /// The rear left passenger.
    RearLeft,
    /// The rear right passenger.
    RearRight,
}

/// The generational slot table behind [`crate::World`].
#[derive(Debug)]
pub(crate) struct EntitySlots {
    generations: Vec<u16>,
    alive: Vec<bool>,
    free: Vec<u32>,
    live: usize,
    retired: usize,
}

impl EntitySlots {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            generations: Vec::with_capacity(capacity),
            alive: Vec::with_capacity(capacity),
            free: Vec::with_capacity(capacity),
            live: 0,
            retired: 0,
        }
    }

    /// Allocates a handle: reuses a free index with a bumped generation, or opens a fresh
    /// index at generation 0.
    pub(crate) fn allocate(&mut self) -> Result<EntityId> {
        if let Some(index) = self.free.pop() {
            let slot = index as usize;
            let previous = self.generations[slot];
            debug_assert!(
                previous < MAX_GENERATION,
                "a retired index must never return to the free list"
            );
            let generation = previous + 1;
            let id = EntityId::new(index, generation).ok_or(Error::IndexSpaceExhausted)?;
            self.generations[slot] = generation;
            self.alive[slot] = true;
            self.live += 1;
            return Ok(id);
        }

        let index =
            u32::try_from(self.generations.len()).map_err(|_| Error::IndexSpaceExhausted)?;
        let id = EntityId::new(index, 0).ok_or(Error::IndexSpaceExhausted)?;
        self.generations.push(0);
        self.alive.push(true);
        self.live += 1;
        Ok(id)
    }

    /// Releases a live handle. Returns `false` when the handle is unknown, already released or
    /// stale, without touching the free list.
    pub(crate) fn release(&mut self, id: EntityId) -> bool {
        if !self.is_live(id) {
            return false;
        }
        let slot = id.index() as usize;
        self.alive[slot] = false;
        self.live -= 1;
        if self.generations[slot] == MAX_GENERATION {
            // Reusing this index would wrap its generation onto one a stale handle can still
            // carry, so retire it instead of returning it to the free list.
            self.retired += 1;
        } else {
            self.free.push(id.index());
        }
        true
    }

    /// Whether `id` names a live entity with the slot's current generation.
    pub(crate) fn is_live(&self, id: EntityId) -> bool {
        let slot = id.index() as usize;
        slot < self.alive.len() && self.alive[slot] && self.generations[slot] == id.generation()
    }

    /// Live handles in slot-index order.
    pub(crate) fn live_ids(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.alive
            .iter()
            .enumerate()
            .filter_map(move |(index, &alive)| {
                if alive {
                    EntityId::new(index as u32, self.generations[index])
                } else {
                    None
                }
            })
    }

    pub(crate) fn generation_column(&self) -> &[u16] {
        &self.generations
    }

    pub(crate) fn live_count(&self) -> usize {
        self.live
    }

    pub(crate) fn free_count(&self) -> usize {
        self.free.len()
    }

    pub(crate) fn retired_count(&self) -> usize {
        self.retired
    }

    pub(crate) fn slot_count(&self) -> usize {
        self.generations.len()
    }
}

#[cfg(test)]
mod tests {
    use sixm_common::EntityId;

    use super::EntitySlots;

    #[test]
    fn reused_index_bumps_generation() {
        let mut slots = EntitySlots::with_capacity(4);
        let first = slots.allocate().expect("allocate first entity");
        assert_eq!(first, EntityId::new(0, 0).expect("generation 0 is valid"));

        assert!(slots.release(first));
        let second = slots.allocate().expect("allocate second entity");
        assert_eq!(second.index(), first.index());
        assert_eq!(second.generation(), first.generation() + 1);
        assert!(slots.is_live(second));
        assert_eq!(slots.slot_count(), 1);
    }

    #[test]
    fn stale_handle_resolves_to_nothing() {
        let mut slots = EntitySlots::with_capacity(4);
        let old = slots.allocate().expect("allocate old entity");
        assert!(slots.release(old));
        let new = slots.allocate().expect("allocate new entity");
        assert_eq!(new.index(), old.index());
        assert_ne!(new.generation(), old.generation());

        assert!(!slots.is_live(old));
        assert!(slots.is_live(new));
        assert!(
            !slots.release(old),
            "a stale handle cannot release the live slot"
        );
        assert!(slots.is_live(new));
    }

    #[test]
    fn release_of_wrapped_generation_retires_index() {
        let mut slots = EntitySlots::with_capacity(4);
        let mut id = slots.allocate().expect("allocate generation 0");
        assert_eq!(id.index(), 0);
        assert_eq!(id.generation(), 0);

        for generation in 1..=super::MAX_GENERATION {
            assert!(slots.release(id));
            id = slots.allocate().expect("allocate next generation");
            assert_eq!(id.index(), 0);
            assert_eq!(id.generation(), generation);
        }

        // The slot has used all 4 096 generations. Its release retires the index instead of
        // putting it back on the free list, where the next reuse would wrap to generation 0.
        assert!(slots.release(id));
        assert_eq!(slots.retired_count(), 1);
        assert_eq!(slots.free_count(), 0);
        assert_eq!(slots.live_count(), 0);
        assert_eq!(slots.slot_count(), 1);

        let next = slots.allocate().expect("allocate fresh index");
        assert_eq!(next.index(), 1);
        assert_eq!(next.generation(), 0);
        assert!(!slots.is_live(id));
        assert_eq!(slots.retired_count(), 1);
    }
}
