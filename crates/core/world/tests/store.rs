//! Spawn/despawn churn, contiguous columns and allocation-free updates through the public API.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::mem::size_of_val;

use sixm_common::{ClientId, EntityId, Tick};
use sixm_world::{
    EntityKind, Error, MAX_ENTITIES, MovementState, Neighbor, Owner, Ownership, PendingUpdate,
    Seat, StateClaim, World, WorldTick,
};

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
    assert_eq!(world.rotation_column().len(), slots);
    assert_eq!(world.velocity_column().len(), slots);
    assert_eq!(world.movement_column().len(), slots);
    assert_eq!(world.health_column().len(), slots);
    assert_eq!(world.flags_column().len(), slots);
    assert_eq!(world.owner_column().len(), slots);
    assert_eq!(world.bucket_column().len(), slots);
    assert_eq!(world.speed_column().len(), slots);
    assert_eq!(world.ownership_column().len(), slots);
    assert_eq!(world.player_column().len(), slots);
    assert_eq!(world.attached_to_column().len(), slots);
    assert_eq!(world.seat_column().len(), slots);
    assert_eq!(world.last_update_tick_column().len(), slots);
    assert_eq!(world.violations_column().len(), slots);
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
        assert!(world.rotation(id).is_some());
        assert!(world.speed(id).is_some());
        assert!(world.ownership(id).is_some());
        assert!(world.last_update_tick(id).is_some());
        assert!(world.violations(id).is_some());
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

/// networking.md §3: the per-column byte costs, and what 2 048 entities weigh.
#[test]
fn column_sizes() {
    let mut world = World::new();
    let count = 16;
    for index in 0..count {
        spawn_test_entity(&mut world, index);
    }

    let mut row = 0usize;
    macro_rules! assert_column {
        ($column:ident, $bytes:expr) => {{
            assert_eq!(world.$column().len(), count, stringify!($column));
            assert_eq!(
                size_of_val(world.$column()),
                count * $bytes,
                stringify!($column)
            );
            row += $bytes;
        }};
    }
    assert_column!(generation_column, 2);
    assert_column!(kind_column, 1);
    assert_column!(model_column, 8);
    assert_column!(position_column, 12);
    assert_column!(velocity_column, 12);
    assert_column!(rotation_column, 12);
    assert_column!(speed_column, 4);
    assert_column!(movement_column, 1);
    assert_column!(health_column, 1);
    assert_column!(flags_column, 1);
    assert_column!(owner_column, 4);
    assert_column!(ownership_column, 8);
    assert_column!(player_column, 4);
    assert_column!(attached_to_column, 8);
    assert_column!(seat_column, 1);
    assert_column!(bucket_column, 2);
    assert_column!(last_update_tick_column, 4);
    assert_column!(violations_column, 1);

    assert_eq!(row, 86);
    let padded = row.next_multiple_of(8);
    assert_eq!(padded, 88);
    assert_eq!(padded * MAX_ENTITIES, 180_224);
}

#[test]
fn generation_reuse() {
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
    assert_eq!(world.rotation(old), None);
    assert_eq!(world.speed(old), None);
    assert_eq!(world.ownership(old), None);
    assert_eq!(world.last_update_tick(old), None);
    assert_eq!(world.violations(old), None);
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
    assert_eq!(world.rotation(new), Some([1.5, 0.0, 0.0]));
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
        rotation: Some([0.75, 0.0, 0.0]),
        speed: Some(0.5),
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

/// Everything a claim can reach, plus everything it must not.
fn row(world: &World, id: EntityId) -> impl PartialEq + std::fmt::Debug + use<> {
    (
        (world.kind(id), world.model(id), world.bucket(id)),
        (world.position(id), world.rotation(id), world.velocity(id)),
        (world.speed(id), world.movement(id), world.health(id)),
        (world.flags(id), world.last_update_tick(id)),
        (world.owner(id), world.ownership(id), world.player(id)),
        (world.attached_to(id), world.seat(id), world.violations(id)),
    )
}

#[test]
fn apply_is_total() {
    let mut world = World::new();
    let id = spawn_test_entity(&mut world, 3);
    let full = StateClaim {
        position: Some([250.0, -40.0, 3.0]),
        rotation: Some([1.0, 0.1, 0.2]),
        velocity: Some([3.0, 4.0, 0.0]),
        speed: Some(5.0),
        movement: Some(MovementState::Run),
        health: Some(77),
        flags: Some(5),
    };
    let before = row(&world, id);

    let nan = f32::NAN;
    let poisoned = [
        (
            "position",
            StateClaim {
                position: Some([0.0, nan, 0.0]),
                ..full
            },
        ),
        (
            "rotation",
            StateClaim {
                rotation: Some([0.0, 0.0, f32::INFINITY]),
                ..full
            },
        ),
        (
            "velocity",
            StateClaim {
                velocity: Some([nan; 3]),
                ..full
            },
        ),
        (
            "speed",
            StateClaim {
                speed: Some(f32::NEG_INFINITY),
                ..full
            },
        ),
    ];
    for (field, claim) in poisoned {
        assert_eq!(
            world.apply(id, &claim, Tick(8)),
            Err(Error::NotFinite { field })
        );
        assert!(
            row(&world, id) == before,
            "{field}: a refusal wrote nothing"
        );
    }

    let unknown = EntityId::new(900, 0).expect("valid id");
    assert_eq!(
        world.apply(unknown, &full, Tick(8)),
        Err(Error::NoSuchEntity { entity: unknown })
    );

    world
        .apply(id, &full, Tick(8))
        .expect("a sane claim applies");
    assert_eq!(world.position(id), full.position);
    assert_eq!(world.rotation(id), full.rotation);
    assert_eq!(world.velocity(id), full.velocity);
    assert_eq!(world.speed(id), full.speed);
    assert_eq!(world.movement(id), full.movement);
    assert_eq!(world.health(id), full.health);
    assert_eq!(world.flags(id), full.flags);
    assert_eq!(world.last_update_tick(id), Some(Tick(8)));
    assert_eq!(world.model(id), Some(3), "a claim cannot change the model");
    assert_eq!(world.owner(id), Some(Owner::Server));

    world
        .apply(id, &StateClaim::default(), Tick(9))
        .expect("an empty claim is a sign of life");
    assert_eq!(world.position(id), full.position);
    assert_eq!(world.last_update_tick(id), Some(Tick(9)));
}

#[test]
fn spawn_refuses_a_position_that_is_not_a_number() {
    let mut world = World::new();
    assert_eq!(
        world.spawn(EntityKind::Ped, 1, [f32::NAN, 0.0, 0.0], 0.0, 0),
        Err(Error::NotFinite { field: "position" })
    );
    assert_eq!(world.slot_count(), 0);
}

#[test]
fn server_written_columns_reset_on_reuse() {
    let mut world = World::new();
    let ped = spawn_test_entity(&mut world, 0);
    let car = world
        .spawn(EntityKind::Vehicle, 2, [0.0; 3], 0.0, 0)
        .expect("spawn the car");
    let state = Ownership::Transferring {
        to: ClientId(4),
        tick: Tick(11),
    };
    world
        .set_ownership(ped, Owner::Client(ClientId(3)), state)
        .expect("live");
    world.set_player(ped, Some(ClientId(3))).expect("live");
    world.attach(ped, car, Seat::FrontRight).expect("both live");
    world.set_violations(ped, 2).expect("live");
    assert_eq!(world.owner(ped), Some(Owner::Client(ClientId(3))));
    assert_eq!(world.ownership(ped), Some(state));
    assert_eq!(world.player(ped), Some(ClientId(3)));
    assert_eq!(world.attached_to(ped), Some(car));
    assert_eq!(world.seat(ped), Some(Seat::FrontRight));
    assert_eq!(world.violations(ped), Some(2));

    assert!(world.despawn(car));
    assert_eq!(world.attached_to(ped), None, "the vehicle is gone");
    assert_eq!(world.seat(ped), None);
    assert_eq!(
        world.attach(ped, car, Seat::Driver),
        Err(Error::NoSuchEntity { entity: car })
    );

    assert!(world.despawn(ped));
    assert!(world.set_player(ped, None).is_err());
    let next = spawn_test_entity(&mut world, 0);
    assert_eq!(next.index(), ped.index());
    assert_eq!(world.owner(next), Some(Owner::Server));
    assert_eq!(world.ownership(next), Some(Ownership::Held));
    assert_eq!(world.player(next), None);
    assert_eq!(world.attached_to(next), None);
    assert_eq!(world.violations(next), Some(0));
}

/// The grid sees a tick's moves, and the tick counts what it could not apply.
#[test]
fn a_tick_applies_in_order_and_counts_refusals() {
    let mut sim = WorldTick::new(World::new());
    let id = spawn_test_entity(sim.world_mut(), 0);
    let gone = spawn_test_entity(sim.world_mut(), 1);
    assert!(sim.world_mut().despawn(gone));
    let update = |entity, x, tick| PendingUpdate {
        entity,
        claim: StateClaim {
            position: Some([x, 0.0, 0.0]),
            ..StateClaim::default()
        },
        tick: Tick(tick),
    };

    let stats = sim.advance(
        Tick(40),
        [
            update(id, 5.0, 38),
            update(gone, 1.0, 38),
            update(id, 900.0, 39),
        ],
    );
    assert_eq!((stats.tick, stats.applied, stats.refused), (Tick(40), 2, 1));
    assert_eq!(sim.world().now(), Tick(40));
    assert_eq!(sim.world().position(id), Some([900.0, 0.0, 0.0]));
    assert_eq!(sim.world().last_update_tick(id), Some(Tick(39)));

    let mut near = Vec::new();
    let grid = sim.world().grid();
    assert_eq!(grid.nearest([0.0; 3], EntityKind::Ped, 8, &mut near), 0);
    assert_eq!(
        grid.nearest([890.0, 0.0, 0.0], EntityKind::Ped, 8, &mut near),
        1
    );
    let late = spawn_test_entity(sim.world_mut(), 0);
    assert_eq!(sim.world().last_update_tick(late), Some(Tick(40)));
}

/// B8: a steady tick, with every entity moving and one query per client, never allocates.
#[test]
fn no_alloc() {
    let mut sim = WorldTick::new(World::new());
    let ids: Vec<EntityId> = (0..256)
        .map(|index| spawn_test_entity(sim.world_mut(), index))
        .collect();
    let mut near: Vec<Neighbor> = Vec::with_capacity(64);
    let mut run = |ticks: std::ops::Range<u32>| {
        let mut applied = 0;
        for tick in ticks {
            let updates = ids
                .iter()
                .enumerate()
                .map(|(index, &entity)| PendingUpdate {
                    entity,
                    claim: StateClaim {
                        // Crosses a cell border every few ticks.
                        position: Some([(tick * 30 + index as u32) as f32, index as f32, 0.0]),
                        ..StateClaim::default()
                    },
                    tick: Tick(tick),
                });
            applied += sim.advance(Tick(tick), updates).applied;
            let center = [(tick * 30) as f32, 0.0, 0.0];
            sim.world()
                .grid()
                .nearest(center, EntityKind::Ped, 64, &mut near);
        }
        applied
    };
    run(0..10);
    let (applied, allocations) = count_allocations(|| run(10..110));
    assert_eq!(applied, 25_600);
    assert_eq!(allocations, 0, "100 ticks allocated {allocations} times");
}
