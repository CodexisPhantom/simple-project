//! Public API tests for [`sixm_proto::HandleTable`] and [`sixm_proto::EntityHandle`].

use sixm_common::EntityId;
use sixm_proto::{EntityHandle, HandleTable, HandleTableError, MAX_HANDLES};

#[test]
fn entity_handle_wire_layout_is_twelve_plus_four_bits() {
    assert_eq!(EntityHandle::INDEX_BITS, 12);
    assert_eq!(EntityHandle::GENERATION_BITS, 4);
    assert_eq!(EntityHandle::INDEX_BITS + EntityHandle::GENERATION_BITS, 16);
    assert_eq!(MAX_HANDLES, 4_096);
    assert_eq!(HandleTable::CAPACITY, 4_096);

    let handle = EntityHandle::new(0x0ABC, 0xD).expect("in-range handle");
    assert_eq!(handle.index(), 0x0ABC);
    assert_eq!(handle.generation(), 0xD);
    assert_eq!(handle.bits(), 0xDABC);
    assert_eq!(EntityHandle::from_bits(0xDABC), handle);

    assert!(EntityHandle::new(4_096, 0).is_none());
    assert!(EntityHandle::new(0, 16).is_none());

    let edge = EntityHandle::new(EntityHandle::MAX_INDEX, EntityHandle::MAX_GENERATION).unwrap();
    assert_eq!(edge.bits(), u16::MAX);
}

#[test]
fn handle_table_returns_the_same_handle_twice() {
    let mut table = HandleTable::new();
    assert!(table.is_empty());

    let entity = EntityId::new(12, 3).unwrap();
    let first = table.handle_for(entity).unwrap();
    let second = table.handle_for(entity).unwrap();

    assert_eq!(first, second);
    assert_eq!(table.len(), 1);
    assert_eq!(table.lookup(entity), Some(first));
    assert_eq!(table.resolve(first), Some(entity));
}

#[test]
fn handle_table_exit_frees_the_slot_and_reuse_bumps_generation() {
    let mut table = HandleTable::new();
    let entity = EntityId::new(40, 1).unwrap();
    let released = table.handle_for(entity).unwrap();

    assert_eq!(table.free(entity), Some(released));
    assert_eq!(table.free(entity), None);
    assert_eq!(table.len(), 0);
    assert_eq!(table.lookup(entity), None);
    assert_eq!(table.resolve(released), None);

    let replacement = EntityId::new(41, 1).unwrap();
    let fresh = table.handle_for(replacement).unwrap();
    assert_eq!(fresh.index(), released.index());
    assert_ne!(fresh.generation(), released.generation());
    assert_eq!(table.resolve(released), None);
    assert_eq!(table.resolve(fresh), Some(replacement));
    assert_eq!(table.lookup(replacement), Some(fresh));
}

#[test]
fn same_kind_slot_reuse_bumps_generation() {
    // Two peds (same kind) reusing the same world slot with a new EntityId generation.
    let mut table = HandleTable::new();
    let first_ped = EntityId::new(7, 1).unwrap();
    let replacement_ped = EntityId::new(7, 2).unwrap();

    let first_handle = table.handle_for(first_ped).unwrap();
    assert_eq!(table.free(first_ped), Some(first_handle));

    let replacement_handle = table.handle_for(replacement_ped).unwrap();
    assert_eq!(replacement_handle.index(), first_handle.index());
    assert_ne!(replacement_handle.generation(), first_handle.generation());
    assert_eq!(table.resolve(first_handle), None);
    assert_eq!(table.resolve(replacement_handle), Some(replacement_ped));
}

/// A client can hold an entity it was not yet told to drop and the next one in the same world slot.
#[test]
fn two_entities_of_one_world_slot_have_handles_of_their_own() {
    let mut table = HandleTable::new();
    let [first, second, third] = [1, 2, 3].map(|generation| EntityId::new(7, generation).unwrap());
    let handles = [first, second, third].map(|entity| table.handle_for(entity).unwrap());
    assert_eq!(table.free(second), Some(handles[1]));
    assert_eq!(table.lookup(first), Some(handles[0]));
    assert_eq!(table.lookup(second), None);
    assert_eq!(table.lookup(third), Some(handles[2]));
}

#[test]
fn handle_table_refuses_to_allocate_past_capacity() {
    let mut table = HandleTable::new();
    let mut handles = Vec::with_capacity(HandleTable::CAPACITY);
    for index in 0..HandleTable::CAPACITY as u32 {
        let entity = EntityId::new(index, 0).unwrap();
        let handle = table.handle_for(entity).unwrap();
        handles.push((entity, handle));
    }
    assert_eq!(table.len(), HandleTable::CAPACITY);
    assert_eq!(
        table.lookup(handles[0].0),
        Some(handles[0].1),
        "first handle survives a full table"
    );
    let last = handles[handles.len() - 1];
    assert_eq!(table.lookup(last.0), Some(last.1));

    let extra = EntityId::new(0, 1).unwrap();
    assert_eq!(table.handle_for(extra), Err(HandleTableError::Full));
    assert_eq!(table.lookup(extra), None);
    assert_eq!(table.len(), HandleTable::CAPACITY);

    // The refusal is actionable: freeing one entity lets the next allocation succeed.
    let (freed_entity, freed_handle) = handles[0];
    assert_eq!(table.free(freed_entity), Some(freed_handle));
    let reallocated = table.handle_for(extra).unwrap();
    assert_eq!(reallocated.index(), freed_handle.index());
    assert_ne!(reallocated.generation(), freed_handle.generation());
    assert_eq!(table.resolve(freed_handle), None);
    assert_eq!(table.resolve(reallocated), Some(extra));
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    fn entity(&mut self) -> EntityId {
        let raw = self.next() as u32;
        let index = raw & ((1 << 20) - 1);
        let generation = (raw >> 20) as u16;
        EntityId::new(index, generation).expect("masked fields are always in range")
    }
}

#[test]
fn handle_table_never_resolves_a_stale_handle_after_random_reuse() {
    const CYCLES: usize = 100_000;
    const MAX_LIVE: usize = 64;

    let mut rng = SplitMix64::new(0x5EED_0156_0000_0001);
    let mut table = HandleTable::new();
    let mut live: Vec<(EntityId, EntityHandle)> = Vec::with_capacity(MAX_LIVE);

    for _ in 0..CYCLES {
        let allocate_only = live.is_empty() || (live.len() < MAX_LIVE && (rng.next() & 1) == 0);
        if allocate_only {
            let mut entity = rng.entity();
            while live.iter().any(|(existing, _)| *existing == entity) {
                entity = rng.entity();
            }
            let handle = table.handle_for(entity).expect("table has free capacity");
            assert_eq!(table.resolve(handle), Some(entity));
            live.push((entity, handle));
            continue;
        }

        let slot = (rng.next() % live.len() as u64) as usize;
        let (old_entity, stale_handle) = live.swap_remove(slot);
        assert_eq!(table.free(old_entity), Some(stale_handle));
        assert_eq!(
            table.resolve(stale_handle),
            None,
            "released handle resolved immediately after free"
        );
        assert_eq!(table.lookup(old_entity), None);

        let mut replacement = rng.entity();
        while replacement == old_entity || live.iter().any(|(existing, _)| *existing == replacement)
        {
            replacement = rng.entity();
        }
        let new_handle = table
            .handle_for(replacement)
            .expect("freed slot is available");
        assert_eq!(
            new_handle.index(),
            stale_handle.index(),
            "LIFO free list must reuse the freed slot"
        );
        assert_ne!(new_handle.generation(), stale_handle.generation());
        assert_eq!(
            table.resolve(stale_handle),
            None,
            "stale handle resolved to the entity that reused its slot"
        );
        assert_eq!(table.resolve(new_handle), Some(replacement));
        live.push((replacement, new_handle));
    }
}

#[test]
fn handle_table_never_exceeds_the_entity_limit() {
    let mut table = HandleTable::with_limit(2);
    let entity = |index| EntityId::new(index, 0).unwrap();
    let first = table.handle_for(entity(1)).unwrap();
    table.handle_for(entity(2)).unwrap();
    assert_eq!(
        table.handle_for(entity(3)),
        Err(HandleTableError::Full),
        "the third"
    );
    assert_eq!(table.handle_for(entity(1)), Ok(first), "already tracked");
    table.free(entity(2)).unwrap();
    assert!(table.handle_for(entity(3)).is_ok());
    assert_eq!(table.len(), 2);
}

/// Open question 9 of networking.md: how often this happens in a session.
#[test]
fn handle_table_counts_generation_wraps() {
    let mut table = HandleTable::new();
    let entity = EntityId::new(1, 0).unwrap();
    let first = table.handle_for(entity).unwrap();
    table.free(entity);
    for _ in 1..16 {
        assert_eq!(table.wraps(), 0);
        assert_ne!(table.handle_for(entity).unwrap(), first);
        table.free(entity);
    }
    assert_eq!(table.wraps(), 1);
    assert_eq!(table.handle_for(entity).unwrap(), first);
}

/// The table takes slots as it needs them. Its handles are those of one with all 4 096 free from
/// the start, slot by slot and generation by generation: the two ends of a connection count on it.
#[test]
fn handle_table_gives_the_handles_of_a_table_with_every_slot_up_front() {
    let mut rng = SplitMix64::new(0x5EED_0437_0000_0001);
    for limit in [1, 80, MAX_HANDLES] {
        let mut table = HandleTable::with_limit(limit);
        // The free slots, the next one last, and the generation of each.
        let mut free: Vec<u16> = (0..=EntityHandle::MAX_INDEX).rev().collect();
        let mut generations = [0u8; MAX_HANDLES];
        let mut live: Vec<(EntityId, EntityHandle)> = Vec::new();
        let (mut entities, mut wraps) = (0u32, 0);
        for step in 0..200_000 {
            // Fills for a while, then empties, so that both ends of the table are reached.
            let adds = if (step / 10_000) % 2 == 0 { 3 } else { 1 };
            if live.is_empty() || rng.next() % 4 < adds {
                // Never one twice, and slots of the world above the number of buckets as well.
                let (index, generation) = (entities * 37 % 8_192, entities / 8_192);
                let entity = EntityId::new(index, generation as u16).unwrap();
                entities += 1;
                let expected = if live.len() < limit {
                    let slot = free.pop().unwrap();
                    Ok(EntityHandle::new(slot, generations[usize::from(slot)]).unwrap())
                } else {
                    Err(HandleTableError::Full)
                };
                assert_eq!(table.handle_for(entity), expected, "step {step}");
                if let Ok(handle) = expected {
                    live.push((entity, handle));
                }
            } else {
                let at = (rng.next() % live.len() as u64) as usize;
                let (entity, handle) = live.swap_remove(at);
                assert_eq!(table.free(entity), Some(handle), "step {step}");
                assert_eq!(table.resolve(handle), None);
                assert_eq!(table.lookup(entity), None);
                let slot = usize::from(handle.index());
                generations[slot] = (generations[slot] + 1) % 16;
                wraps += u64::from(generations[slot] == 0);
                free.push(handle.index());
            }
            if let Some(&(entity, handle)) = live.get(rng.next() as usize % live.len().max(1)) {
                assert_eq!(table.lookup(entity), Some(handle));
                assert_eq!(table.resolve(handle), Some(entity));
            }
            assert_eq!(table.len(), live.len());
        }
        assert_eq!(table.wraps(), wraps);
    }
}
