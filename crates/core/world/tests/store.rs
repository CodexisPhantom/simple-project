//! Spawn/despawn churn, contiguous columns and allocation-free updates through the public API.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::mem::{size_of, size_of_val};

use sixm_common::{EntityId, Tick};
use sixm_world::{EntityKind, Error, MAX_ENTITIES, MovementState, Owner, StateClaim, World};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with the same layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn count_allocations<T>(f: impl FnOnce() -> T) -> (T, usize) {
    // Touch the TLS cells before arming the counter so their initialization is
    // not counted.
    ALLOCATIONS.with(|_| {});
    COUNTING.with(|_| {});
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|counting| counting.set(true));
    let result = f();
    COUNTING.with(|counting| counting.set(false));
    let allocations = ALLOCATIONS.with(Cell::get);
    (result, allocations)
}

fn spawn_test_entity(world: &mut World, index: usize) -> EntityId {
    world
        .spawn(
            EntityKind::Ped,
            index as u64,
            [index as f32, 0.0, 0.0],
            0.0,
            0,
        )
        .expect("spawn succeeds below the cap")
}

fn assert_column_lengths(world: &World, slots: usize) {
    assert_eq!(world.generation_column().len(), slots);
    assert_eq!(world.kind_column().len(), slots);
    assert_eq!(world.model_column().len(), slots);
    assert_eq!(world.position_column().len(), slots);
    assert_eq!(world.heading_column().len(), slots);
    assert_eq!(world.velocity_column().len(), slots);
    assert_eq!(world.movement_column().len(), slots);
    assert_eq!(world.health_column().len(), slots);
    assert_eq!(world.flags_column().len(), slots);
    assert_eq!(world.owner_column().len(), slots);
    assert_eq!(world.bucket_column().len(), slots);
}

#[test]
fn spawn_despawn_churn_keeps_store_consistent() {
    let mut world = World::new();
    let mut live: Vec<EntityId> = (0..32)
        .map(|index| spawn_test_entity(&mut world, index))
        .collect();

    // One churn step warms the free list so the steady-state live set is fixed.
    let replacement = spawn_test_entity(&mut world, 32);
    let dropped = live.remove(0);
    assert!(world.despawn(dropped));
    live.push(replacement);

    let slots_after_warmup = world.slot_count();
    let position_pointer = world.position_column().as_ptr();
    let kind_pointer = world.kind_column().as_ptr();
    let mut despawned = Vec::with_capacity(10_000);

    for cycle in 0..10_000usize {
        let spawned = world
            .spawn(
                if cycle % 2 == 0 {
                    EntityKind::Ped
                } else {
                    EntityKind::Vehicle
                },
                cycle as u64,
                [cycle as f32, 1.0, 2.0],
                0.25,
                (cycle % 3) as u16,
            )
            .expect("cycle spawn succeeds");
        let old = live.remove(0);
        assert!(world.despawn(old), "cycle {cycle}: live handle despawns");
        assert!(
            !world.is_live(old),
            "cycle {cycle}: retired handle is stale"
        );
        despawned.push(old);
        assert_eq!(world.kind_column().len(), slots_after_warmup);
        live.push(spawned);
        assert!(world.is_live(spawned), "cycle {cycle}: new handle resolves");
        assert!(
            world.live_count() + world.free_count() + world.retired_count() == world.slot_count(),
            "cycle {cycle}: every slot is live, free or retired"
        );
    }

    assert_eq!(
        world.slot_count(),
        slots_after_warmup,
        "no slot growth after warm-up"
    );
    assert_eq!(world.live_count(), 32);
    assert_eq!(
        world.free_count() + world.live_count() + world.retired_count(),
        slots_after_warmup
    );
    assert_column_lengths(&world, slots_after_warmup);
    assert_eq!(
        world.position_column().as_ptr(),
        position_pointer,
        "position column did not reallocate"
    );
    assert_eq!(
        world.kind_column().as_ptr(),
        kind_pointer,
        "kind column did not reallocate"
    );

    for &id in &live {
        assert!(world.is_live(id));
        assert!(world.kind(id).is_some());
        assert!(world.model(id).is_some());
        assert!(world.position(id).is_some());
        assert!(world.heading(id).is_some());
        assert!(world.velocity(id).is_some());
        assert!(world.movement(id).is_some());
        assert!(world.health(id).is_some());
        assert!(world.flags(id).is_some());
        assert!(world.owner(id).is_some());
        assert!(world.bucket(id).is_some());
    }

    let listed: Vec<EntityId> = world.entities().collect();
    let mut expected = live.clone();
    expected.sort_by_key(|id| id.index());
    assert_eq!(listed, expected, "iteration is in slot-index order");

    for id in despawned {
        assert!(!world.is_live(id), "stale handle must never resolve");
        assert_eq!(world.kind(id), None);
    }

    for id in live {
        assert!(world.despawn(id));
    }
    assert_eq!(world.live_count(), 0);
    assert_eq!(world.free_count(), slots_after_warmup);
    assert_eq!(world.retired_count(), 0);
    assert_column_lengths(&world, slots_after_warmup);
}

#[test]
fn columns_are_contiguous_arrays() {
    let mut world = World::new();
    let count = 16;
    for index in 0..count {
        spawn_test_entity(&mut world, index);
    }
    assert_eq!(world.slot_count(), count);
    assert_eq!(world.live_count(), count);

    macro_rules! assert_column {
        ($column:expr, $ty:ty) => {{
            let column = $column;
            assert_eq!(column.len(), count);
            assert_eq!(
                size_of_val(column),
                count * size_of::<$ty>(),
                concat!("column ", stringify!($column))
            );
        }};
    }

    assert_column!(world.generation_column(), u16);
    assert_column!(world.kind_column(), EntityKind);
    assert_column!(world.model_column(), u64);
    assert_column!(world.position_column(), [f32; 3]);
    assert_column!(world.heading_column(), f32);
    assert_column!(world.velocity_column(), [f32; 3]);
    assert_column!(world.movement_column(), MovementState);
    assert_column!(world.health_column(), u8);
    assert_column!(world.flags_column(), u8);
    assert_column!(world.owner_column(), Owner);
    assert_column!(world.bucket_column(), u16);
}

#[test]
fn stale_handle_resolves_to_nothing_after_reuse() {
    let mut world = World::new();
    let old = spawn_test_entity(&mut world, 0);
    assert!(world.despawn(old));
    assert!(!world.despawn(old), "double despawn is refused");

    let new = world
        .spawn(EntityKind::Vehicle, 9, [0.0, 1.0, 0.0], 1.5, 2)
        .expect("respawn succeeds");
    assert_eq!(new.index(), old.index());
    assert_eq!(new.generation(), old.generation() + 1);

    assert!(!world.is_live(old));
    assert_eq!(world.kind(old), None);
    assert_eq!(world.model(old), None);
    assert_eq!(world.position(old), None);
    assert_eq!(world.heading(old), None);
    assert_eq!(world.velocity(old), None);
    assert_eq!(world.movement(old), None);
    assert_eq!(world.health(old), None);
    assert_eq!(world.flags(old), None);
    assert_eq!(world.owner(old), None);
    assert_eq!(world.bucket(old), None);

    let claim = StateClaim {
        position: Some([9.0, 9.0, 9.0]),
        ..StateClaim::default()
    };
    let error = world
        .apply(old, &claim, Tick(1))
        .expect_err("stale apply is refused");
    assert_eq!(error, Error::NoSuchEntity { entity: old });

    assert!(world.is_live(new));
    assert_eq!(world.kind(new), Some(EntityKind::Vehicle));
    assert_eq!(world.model(new), Some(9));
    assert_eq!(world.position(new), Some([0.0, 1.0, 0.0]));
    assert_eq!(world.heading(new), Some(1.5));
    assert_eq!(world.velocity(new), Some([0.0; 3]));
    assert_eq!(world.movement(new), Some(MovementState::Idle));
    assert_eq!(world.health(new), Some(u8::MAX));
    assert_eq!(world.flags(new), Some(0));
    assert_eq!(world.owner(new), Some(Owner::Server));
    assert_eq!(world.bucket(new), Some(2));
}

#[test]
fn applied_updates_do_not_allocate() {
    let mut world = World::new();
    let id = spawn_test_entity(&mut world, 0);
    let claim = StateClaim {
        position: Some([1.5, 2.0, 3.0]),
        heading: Some(0.75),
        velocity: Some([0.5, 0.0, 0.0]),
        movement: Some(MovementState::Walk),
        health: Some(90),
        flags: Some(1),
    };

    for tick in 0..10u32 {
        let applied = world.apply(id, &claim, Tick(tick)).expect("warm-up apply");
        assert_eq!(applied.entity, id);
    }

    let ((), allocations) = count_allocations(|| {
        for tick in 0..1_000u32 {
            world.apply(id, &claim, Tick(tick)).expect("apply");
        }
    });
    assert_eq!(
        allocations, 0,
        "1 000 applied updates allocated {allocations} times"
    );
    assert_eq!(world.position(id), Some([1.5, 2.0, 3.0]));
    assert_eq!(world.movement(id), Some(MovementState::Walk));
}

#[test]
fn spawn_stops_at_the_world_cap() {
    let mut world = World::new();
    spawn_test_entity(&mut world, 0);
    let position_pointer = world.position_column().as_ptr();
    for index in 1..MAX_ENTITIES {
        spawn_test_entity(&mut world, index);
    }
    assert_eq!(world.live_count(), MAX_ENTITIES);
    assert_eq!(
        world.position_column().as_ptr(),
        position_pointer,
        "spawning up to the cap uses reserved spare capacity instead of reallocating"
    );

    let error = world
        .spawn(EntityKind::Vehicle, 0, [0.0; 3], 0.0, 0)
        .expect_err("spawn past the cap is refused");
    assert_eq!(
        error,
        Error::Capacity {
            capacity: MAX_ENTITIES
        }
    );
    assert_eq!(world.live_count(), MAX_ENTITIES);
}
