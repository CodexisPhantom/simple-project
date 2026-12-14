//! The per-client entity handle table (networking.md §5.3, §6).
//!
//! A snapshot record carries an [`EntityHandle`], never the server's
//! `EntityId`: a 12-bit client-local index plus a 4-bit generation, 16 bits
//! on the datagram. The index means "one of the things this client is
//! currently tracking"; the server chooses it per client. The generation
//! bumps every time a slot is reused, so a late datagram carrying a stale
//! handle resolves to nothing instead of resurrecting the wrong ped.
//!
//! The table is preallocated at construction (all 4 096 slots, the entity
//! map reserved at full capacity), so the per-record lookup and allocation
//! on the encode path perform no allocation (budget B5).

use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use sixm_common::EntityId;

/// Live handles a per-client table can hold: every value of the 12-bit index.
pub const MAX_LIVE_HANDLES: usize = 1 << 12;

/// A client-local entity handle: a 12-bit index plus a 4-bit generation,
/// packed into a `u16` with the index in the low 12 bits and the generation
/// in the high 4 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityHandle(u16);

impl EntityHandle {
    /// Bits reserved for the client-local index.
    pub const INDEX_BITS: u32 = 12;
    /// Bits reserved for the generation.
    pub const GENERATION_BITS: u32 = 4;
    /// Largest valid index: 12 bits, all set.
    pub const MAX_INDEX: u16 = ((1 << Self::INDEX_BITS) - 1) as u16;
    /// Largest valid generation: 4 bits, all set.
    pub const MAX_GENERATION: u8 = ((1 << Self::GENERATION_BITS) - 1) as u8;

    /// Checked constructor: `None` when `index` exceeds 12 bits or
    /// `generation` exceeds 4 bits.
    pub const fn new(index: u16, generation: u8) -> Option<Self> {
        if index > Self::MAX_INDEX || generation > Self::MAX_GENERATION {
            return None;
        }
        Some(Self((generation as u16) << Self::INDEX_BITS | index))
    }

    /// A handle from its packed 16 wire bits. Every `u16` splits into a
    /// valid index and generation, so this cannot fail.
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// The 12-bit client-local index.
    pub const fn index(self) -> u16 {
        self.0 & Self::MAX_INDEX
    }

    /// The 4-bit generation.
    pub const fn generation(self) -> u8 {
        (self.0 >> Self::INDEX_BITS) as u8
    }

    /// The packed 16 wire bits: generation in the high 4 bits, index in
    /// the low 12.
    pub const fn get(self) -> u16 {
        self.0
    }

    const fn from_parts(index: u16, generation: u8) -> Self {
        Self((generation as u16) << Self::INDEX_BITS | index)
    }
}

/// Allocation failed because one client already tracks
/// [`MAX_LIVE_HANDLES`] live entities. The caller can act on it: interest
/// management treats it as "shrink the set" (M4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleError {
    /// The table holds the maximum number of live handles.
    TableFull,
}

impl fmt::Display for HandleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TableFull => {
                write!(
                    f,
                    "entity handle table full: {MAX_LIVE_HANDLES} live handles"
                )
            }
        }
    }
}

impl Error for HandleError {}

/// One handle slot: its current occupant, if any, and the occupant's
/// generation. The generation bumps at release, so a freed slot's stored
/// generation already differs from the stale handle's and is the generation
/// the next occupant will carry.
#[derive(Clone, Copy)]
struct Slot {
    entity: Option<EntityId>,
    generation: u8,
}

/// The handle table for one client: assigns each tracked entity a stable
/// [`EntityHandle`] for as long as the entity stays in the client's
/// interest set.
///
/// Allocation is deterministic: fresh slots are handed out in index order,
/// and a released slot goes on a stack so the next allocation reuses it
/// (with its generation bumped).
pub struct HandleTable {
    slots: Box<[Slot; MAX_LIVE_HANDLES]>,
    /// Entity -> slot index, for the lookup the record encoder calls.
    /// Reserved at full capacity in [`HandleTable::new`], so lookups and
    /// allocations after construction do not allocate.
    by_entity: HashMap<EntityId, u16>,
    /// Released slot indices awaiting reuse, most recent on top.
    free: Vec<u16>,
    /// Next never-used slot index.
    next_index: u16,
}

impl HandleTable {
    /// A handle for `entity`: the existing one if the entity is already
    /// tracked, a fresh allocation on first sight.
    ///
    /// Fails with [`HandleError::TableFull`] when the client already tracks
    /// [`MAX_LIVE_HANDLES`] entities and `entity` is not one of them; an
    /// already-tracked entity still returns its handle on a full table.
    pub fn allocate(&mut self, entity: EntityId) -> Result<EntityHandle, HandleError> {
        if let Some(&index) = self.by_entity.get(&entity) {
            return Ok(self.handle_at(index));
        }
        if self.by_entity.len() >= MAX_LIVE_HANDLES {
            return Err(HandleError::TableFull);
        }
        let index = match self.free.pop() {
            Some(index) => index,
            None => {
                let index = self.next_index;
                self.next_index += 1;
                index
            }
        };
        self.slots[index as usize].entity = Some(entity);
        self.by_entity.insert(entity, index);
        Ok(self.handle_at(index))
    }

    /// The handle already assigned to `entity`, without allocating one.
    pub fn handle_of(&self, entity: EntityId) -> Option<EntityHandle> {
        self.by_entity
            .get(&entity)
            .map(|&index| self.handle_at(index))
    }

    /// Resolve a handle to the entity it currently names. A handle whose
    /// entity exited, or whose slot has since been reused under a bumped
    /// generation, resolves to `None` rather than to a different entity.
    pub fn resolve(&self, handle: EntityHandle) -> Option<EntityId> {
        let slot = self.slots.get(handle.index() as usize)?;
        match slot.entity {
            Some(entity) if slot.generation == handle.generation() => Some(entity),
            _ => None,
        }
    }

    /// Free `entity`'s handle (on `EntityExit`), returning the handle it
    /// had. The slot's generation bumps now, so the next allocation of the
    /// slot — for any entity — carries a different generation.
    pub fn release(&mut self, entity: EntityId) -> Option<EntityHandle> {
        let index = self.by_entity.remove(&entity)?;
        let slot = &mut self.slots[index as usize];
        let handle = EntityHandle::from_parts(index, slot.generation);
        slot.entity = None;
        slot.generation = slot.generation.wrapping_add(1) & EntityHandle::MAX_GENERATION;
        self.free.push(index);
        Some(handle)
    }

    /// Live handles currently assigned.
    pub fn len(&self) -> usize {
        self.by_entity.len()
    }

    /// True when no entity is tracked.
    pub fn is_empty(&self) -> bool {
        self.by_entity.is_empty()
    }

    fn handle_at(&self, index: u16) -> EntityHandle {
        EntityHandle::from_parts(index, self.slots[index as usize].generation)
    }

    /// An empty table with all 4 096 slots preallocated.
    pub fn new() -> Self {
        Self {
            slots: Box::new(std::array::from_fn(|_| Slot {
                entity: None,
                generation: 0,
            })),
            by_entity: HashMap::with_capacity(MAX_LIVE_HANDLES),
            free: Vec::with_capacity(MAX_LIVE_HANDLES),
            next_index: 0,
        }
    }
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new()
    }
}
