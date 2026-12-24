//! Client-local entity handles and the per-client handle table.
//!
//! The wire carries an [`EntityHandle`]: a 12-bit index into the client's tracked set plus a
//! 4-bit generation (networking.md §5.3). [`HandleTable`] maps a server [`EntityId`] to that
//! handle and back, allocates a slot on first sight, frees it on exit, and bumps the 4-bit
//! generation when the slot is reused so a stale handle resolves to nothing rather than a
//! different entity (networking.md §6 item 6).

use std::fmt;

use sixm_common::EntityId;

/// Maximum number of live handles one client can track (12-bit index, 4 096 slots).
pub const MAX_HANDLES: usize = 1 << EntityHandle::INDEX_BITS;

/// A client-local wire handle: a 12-bit slot index plus a 4-bit generation.
///
/// The 16-bit wire value keeps the index in the low 12 bits and the generation in the high 4
/// bits. The handle is only meaningful to the client it was allocated for; it is never a global
/// id, and resolving it must go through that client's [`HandleTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityHandle(u16);

impl EntityHandle {
    /// Bits in the client-local slot index (12): 4 096 tracked entities per client.
    pub const INDEX_BITS: u32 = 12;

    /// Bits in the handle generation (4).
    pub const GENERATION_BITS: u32 = 4;

    /// Largest valid slot index (4 095).
    pub const MAX_INDEX: u16 = (1u16 << Self::INDEX_BITS) - 1;

    /// Largest valid generation (15).
    pub const MAX_GENERATION: u8 = (1u8 << Self::GENERATION_BITS) - 1;

    /// Creates a handle from a 12-bit index and a 4-bit generation.
    ///
    /// Returns `None` when either field is out of range.
    pub const fn new(index: u16, generation: u8) -> Option<Self> {
        if index > Self::MAX_INDEX || generation > Self::MAX_GENERATION {
            return None;
        }
        Some(Self(index | ((generation as u16) << Self::INDEX_BITS)))
    }

    /// Creates a handle from its 16-bit wire representation (all bit patterns are valid).
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// The 16-bit wire representation: 12-bit index low, 4-bit generation high.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The 12-bit slot index into the owning client's handle table.
    pub const fn index(self) -> u16 {
        self.0 & Self::MAX_INDEX
    }

    /// The 4-bit generation guard against stale references.
    pub const fn generation(self) -> u8 {
        (self.0 >> Self::INDEX_BITS) as u8
    }
}

/// Why a handle allocation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleTableError {
    /// As many handles are live as the table allows. Interest management acts on this by shrinking the
    /// client's tracked set before the next allocation.
    Full,
}

impl fmt::Display for HandleTableError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => formatter.write_str("handle table is full"),
        }
    }
}

impl std::error::Error for HandleTableError {}

const NONE: u16 = u16::MAX;
const BUCKET_COUNT: usize = MAX_HANDLES;

#[derive(Clone, Copy, Debug)]
struct Slot {
    entity: EntityId,
    next: u16,
    generation: u8,
    occupied: bool,
}

/// Per-client wire handles: allocate on first sight, free on exit, bump the generation on reuse.
///
/// The table takes memory for as many slots as were ever live at once, of the 4 096 there are, so
/// that only a new high mark allocates. The handles are those of a table with all its slots free
/// from the start: the freed ones are taken again, the last first, and then the next new one.
///
/// A freed slot stays reserved and its 4-bit generation increments, so the released handle is stale
/// and the next allocation of that slot carries a different generation. The 4-bit generation wraps
/// after 16 reuses; [`HandleTable::wraps`] counts how often, which open question 9 of
/// networking.md needs to decide whether 4 bits are enough.
#[derive(Debug)]
pub struct HandleTable {
    /// The slots used so far.
    slots: Vec<Slot>,
    /// The first slot of each chain, by bucket, as far as buckets were used.
    buckets: Vec<u16>,
    /// The freed slots, last first. Those never used are not on the list.
    free_head: u16,
    live: usize,
    limit: usize,
    wraps: u64,
}

impl HandleTable {
    /// Number of handles one client can track at once (4 096).
    pub const CAPACITY: usize = MAX_HANDLES;

    /// Creates an empty table for up to 4 096 handles.
    pub fn new() -> Self {
        Self::with_limit(MAX_HANDLES)
    }

    /// Creates an empty table that never holds more than `limit` handles at once: the number of
    /// entities the client's game build can take. It changes nothing on the wire.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            slots: Vec::new(),
            buckets: Vec::new(),
            free_head: NONE,
            live: 0,
            limit: limit.min(MAX_HANDLES),
            wraps: 0,
        }
    }

    /// Returns the handle for `entity`, allocating a free slot on first sight.
    ///
    /// A second sighting of the same entity returns the same handle. When the limit is reached
    /// this returns [`HandleTableError::Full`] without evicting anything.
    pub fn handle_for(&mut self, entity: EntityId) -> Result<EntityHandle, HandleTableError> {
        if let Some(index) = self.find_slot(entity) {
            let slot = self.slots[index];
            return Ok(EntityHandle::from_bits(handle_bits(index, slot.generation)));
        }
        if self.live >= self.limit {
            return Err(HandleTableError::Full);
        }

        let index = match self.free_head {
            // Every slot there is, is taken. The limit leaves room for one more.
            NONE => {
                self.slots.push(Slot {
                    entity,
                    next: NONE,
                    generation: 0,
                    occupied: false,
                });
                self.slots.len() - 1
            }
            head => {
                let index = usize::from(head);
                self.free_head = self.slots[index].next;
                index
            }
        };
        let generation = self.slots[index].generation;

        let bucket = bucket_of(entity);
        if bucket >= self.buckets.len() {
            self.buckets.resize((bucket + 1).next_power_of_two(), NONE);
        }
        let slot = &mut self.slots[index];
        slot.entity = entity;
        slot.occupied = true;
        slot.next = self.buckets[bucket];
        self.buckets[bucket] = index as u16;
        self.live += 1;

        Ok(EntityHandle::from_bits(handle_bits(index, generation)))
    }

    /// Looks up the handle already assigned to `entity` without allocating.
    pub fn lookup(&self, entity: EntityId) -> Option<EntityHandle> {
        let index = self.find_slot(entity)?;
        let slot = self.slots[index];
        Some(EntityHandle::from_bits(handle_bits(index, slot.generation)))
    }

    /// Resolves a wire handle to its live entity.
    ///
    /// Returns `None` when the handle was released or its generation does not match the entity
    /// now occupying the slot.
    pub fn resolve(&self, handle: EntityHandle) -> Option<EntityId> {
        let index = usize::from(handle.index());
        let slot = self.slots.get(index)?;
        (slot.occupied && slot.generation == handle.generation()).then_some(slot.entity)
    }

    /// Frees the slot held by `entity` on exit and returns the invalidated handle.
    ///
    /// The slot's generation increments before it is returned to the free list, so the released
    /// handle can never resolve to a later entity in the same slot. Returns `None` when `entity`
    /// has no handle.
    pub fn free(&mut self, entity: EntityId) -> Option<EntityHandle> {
        let bucket = bucket_of(entity);
        let mut previous = NONE;
        let mut cursor = self.first_of(bucket);

        while cursor != NONE {
            let index = usize::from(cursor);
            let slot = self.slots[index];
            if slot.occupied && slot.entity == entity {
                let released = EntityHandle::from_bits(handle_bits(index, slot.generation));
                if previous == NONE {
                    self.buckets[bucket] = slot.next;
                } else {
                    self.slots[usize::from(previous)].next = slot.next;
                }
                let freed = &mut self.slots[index];
                freed.occupied = false;
                freed.generation = next_generation(freed.generation);
                self.wraps += u64::from(freed.generation == 0);
                freed.next = self.free_head;
                self.free_head = index as u16;
                self.live -= 1;
                return Some(released);
            }
            previous = cursor;
            cursor = slot.next;
        }

        None
    }

    /// Number of live handles currently allocated.
    pub fn len(&self) -> usize {
        self.live
    }

    /// How many times a slot's generation came back to zero. From then on a handle released 16
    /// reuses ago would be valid again.
    pub fn wraps(&self) -> u64 {
        self.wraps
    }

    /// Whether no handles are allocated.
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// The first slot of the chain of `bucket`.
    fn first_of(&self, bucket: usize) -> u16 {
        self.buckets.get(bucket).copied().unwrap_or(NONE)
    }

    fn find_slot(&self, entity: EntityId) -> Option<usize> {
        let mut cursor = self.first_of(bucket_of(entity));
        while cursor != NONE {
            let index = usize::from(cursor);
            let slot = self.slots[index];
            if slot.occupied && slot.entity == entity {
                return Some(index);
            }
            cursor = slot.next;
        }
        None
    }
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new()
    }
}

fn handle_bits(index: usize, generation: u8) -> u16 {
    (index as u16) | (u16::from(generation) << EntityHandle::INDEX_BITS)
}

fn next_generation(generation: u8) -> u8 {
    (generation + 1) & EntityHandle::MAX_GENERATION
}

/// The slot of the entity in its world, which no other live entity has and which is below the
/// number of buckets. A hash would spread the few entities of a client over all the buckets, and a
/// server with many clients, each with a table, would miss the cache for each of them.
fn bucket_of(entity: EntityId) -> usize {
    (entity.index() as usize) & (BUCKET_COUNT - 1)
}
