//! Handle table behaviour through the public API (M3-015).

use sixm_common::EntityId;
use sixm_proto::{EntityHandle, HandleError, HandleTable, MAX_LIVE_HANDLES};

fn entity(index: u32, generation: u16) -> EntityId {
    EntityId::new(index, generation).unwrap()
}

#[test]
fn entity_handle_bit_split_is_12_plus_4() {
    assert_eq!(EntityHandle::INDEX_BITS + EntityHandle::GENERATION_BITS, 16);
    assert_eq!(EntityHandle::INDEX_BITS, 12);
    assert_eq!(EntityHandle::GENERATION_BITS, 4);
    assert_eq!(MAX_LIVE_HANDLES, 4096);
}

#[test]
fn entity_handle_constructor_rejects_out_of_range_parts() {
    assert_eq!(EntityHandle::new(1 << 12, 0), None);
    assert_eq!(EntityHandle::new(0, 1 << 4), None);
    assert_eq!(
        EntityHandle::new(EntityHandle::MAX_INDEX, EntityHandle::MAX_GENERATION)
            .unwrap()
            .get(),
        u16::MAX
    );
}

#[test]
fn entity_handle_raw_round_trips_index_and_generation() {
    let handle = EntityHandle::new(4095, 15).unwrap();
    assert_eq!(handle.index(), 4095);
    assert_eq!(handle.generation(), 15);
    assert_eq!(EntityHandle::from_raw(handle.get()), handle);
    assert_eq!(EntityHandle::from_raw(0x0000).index(), 0);
    assert_eq!(EntityHandle::from_raw(0xFFFF).generation(), 15);
}

#[test]
fn first_sighting_allocates_and_second_sighting_returns_same_handle() {
    let mut table = HandleTable::new();
    let first = entity(10, 0);
    let handle = table.allocate(first).unwrap();
    assert_eq!(table.handle_of(first), Some(handle));
    assert_eq!(table.allocate(first).unwrap(), handle);
    assert_eq!(table.len(), 1);
    assert_eq!(table.resolve(handle), Some(first));
}

#[test]
fn exit_frees_the_handle_and_next_allocation_reuses_the_slot() {
    let mut table = HandleTable::new();
    let leaving = entity(10, 0);
    let stale = table.allocate(leaving).unwrap();

    assert_eq!(table.release(leaving), Some(stale));
    assert_eq!(table.handle_of(leaving), None);
    // A released handle resolves to nothing.
    assert_eq!(table.resolve(stale), None);
    assert!(table.is_empty());

    let entering = entity(20, 0);
    let reused = table.allocate(entering).unwrap();
    assert_eq!(reused.index(), stale.index());
    assert_ne!(reused.generation(), stale.generation());
    assert_eq!(table.resolve(reused), Some(entering));
    // The released handle still resolves to nothing, not to `entering`.
    assert_eq!(table.resolve(stale), None);
}

#[test]
fn generation_bumps_on_reuse_even_when_new_entity_is_same_kind() {
    // The table has no kind input: any different `EntityId` occupying a
    // reused slot gets the bumped generation. Two peds are the same kind,
    // and this is the case that reaches a bug in the field, so assert it
    // explicitly rather than reading it off the type.
    let mut table = HandleTable::new();
    let first_ped = entity(10, 3);
    let stale = table.allocate(first_ped).unwrap();

    table.release(first_ped);
    let second_ped = entity(11, 3);
    let reused = table.allocate(second_ped).unwrap();

    assert_eq!(reused.index(), stale.index());
    assert_eq!(
        reused.generation(),
        stale.generation().wrapping_add(1) & EntityHandle::MAX_GENERATION
    );
    assert_ne!(reused, stale);
    assert_eq!(table.resolve(stale), None);
    assert_eq!(table.resolve(reused), Some(second_ped));
}

#[test]
fn table_refuses_to_allocate_past_4096_live_handles() {
    let mut table = HandleTable::new();
    for index in 0..MAX_LIVE_HANDLES {
        table.allocate(entity(index as u32, 0)).unwrap();
    }
    assert_eq!(table.len(), 4096);

    // The 4 097th distinct entity is refused with an actionable error.
    assert_eq!(
        table.allocate(entity(MAX_LIVE_HANDLES as u32, 0)),
        Err(HandleError::TableFull)
    );

    // An already-tracked entity still returns its handle on a full table.
    let tracked = entity(7, 0);
    assert_eq!(
        table.allocate(tracked),
        Ok(table.handle_of(tracked).unwrap())
    );

    // Freeing one slot makes room again, under a bumped generation.
    let freed = entity(7, 0);
    let freed_handle = table.handle_of(freed).unwrap();
    table.release(freed);
    let newcomer = entity(MAX_LIVE_HANDLES as u32, 0);
    let reused = table.allocate(newcomer).unwrap();
    assert_eq!(reused.index(), freed_handle.index());
    assert_ne!(reused.generation(), freed_handle.generation());
    assert_eq!(table.resolve(freed_handle), None);
}

#[test]
fn releasing_an_unknown_entity_returns_none() {
    let mut table = HandleTable::new();
    assert_eq!(table.release(entity(99, 0)), None);
    assert!(table.is_empty());
}

/// A tiny seeded PRNG (xorshift64*) so the randomised test needs no
/// dependency beyond `sixm-common` and is fully reproducible.
struct SeededRng(u64);

impl SeededRng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn entity_id(&mut self) -> EntityId {
        let index = (self.next() & u64::from(EntityId::MAX_INDEX)) as u32;
        let generation = (self.next() & u64::from(EntityId::MAX_GENERATION)) as u16;
        entity(index, generation)
    }
}

#[test]
fn stale_handle_resolves_to_nothing_in_100000_randomised_cycles() {
    let mut table = HandleTable::new();
    let mut rng = SeededRng(0x5EED_0150_9E5D_0001);
    for _ in 0..100_000 {
        let first = rng.entity_id();
        let stale = table.allocate(first).unwrap();
        assert_eq!(table.resolve(stale), Some(first));

        table.release(first);
        assert_eq!(table.resolve(stale), None);

        // A replacement entity, never the one just released.
        let mut replacement = rng.entity_id();
        while replacement == first {
            replacement = rng.entity_id();
        }
        let reused = table.allocate(replacement).unwrap();
        assert_ne!(reused, stale);
        assert_eq!(table.resolve(stale), None);
        assert_eq!(table.resolve(reused), Some(replacement));

        table.release(replacement);
    }
    assert!(table.is_empty());
}
