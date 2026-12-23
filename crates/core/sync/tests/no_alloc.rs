//! B8: what runs in every tick allocates nothing once its buffers exist.

mod scene;
mod town;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use scene::Scene;
use sixm_common::Tick;
use sixm_proto::ControlMessage;
use sixm_proto::HandleTable;
use sixm_proto::control::{Seat, TakebackReason};
use sixm_sync::{
    BaselineRing, CreateConfig, Creation, Creator, Intake, InterestConfig, InterestSet, Limits,
    ModelList, Occupants, Screened, SnapshotConfig, Update, Validator, Verdict,
};
use sixm_telemetry::metrics::Registry;
use sixm_world::{EntityKind, Focus, StateClaim};
use town::{ANA, BEN, CLEO, Town};

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with the same layout and pointer
// arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|count| count.set(count.get() + 1));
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

#[test]
fn no_alloc_in_a_hundred_ticks_of_snapshots() {
    let mut scene = Scene::acked(64, 16);
    let before = ALLOCATIONS.with(Cell::get);
    let mut bytes = 0;
    for tick in 1..=100 {
        scene.move_all(tick);
        bytes += scene
            .snapshot(|datagram| assert!(!datagram.is_empty()))
            .bytes;
        scene.ack();
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert!(bytes > 90_000, "{bytes} bytes: every tick moves everyone");
    assert_eq!(allocations, 0);
}

#[test]
fn no_alloc_in_the_ownership_pass() {
    let mut town = Town::new();
    let before = ALLOCATIONS.with(Cell::get);
    for _ in 0..100 {
        // In, along, out; one player who asks for a taken seat, and one who is frozen.
        town.request(ANA, Seat::Driver);
        town.request(BEN, Seat::Driver);
        town.ticks(2, &[ANA, BEN]);
        town.request(BEN, Seat::FrontRight);
        town.ticks(2, &[ANA, BEN]);
        town.freeze(town.ped(CLEO), TakebackReason::Silent);
        for (client, seat) in [(BEN, Seat::FrontRight), (ANA, Seat::Driver)] {
            town.table
                .release_seat(&mut town.world, client, town.car, seat);
        }
        assert!(!town.notices.is_empty());
        town.notices.clear();
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert_eq!(allocations, 0);
}

#[test]
fn no_alloc_in_the_validation_pass() {
    let mut town = Town::new();
    let rejects = Registry::new().counter("rejects").expect("new registry");
    let mut validator = Validator::new(Limits::default(), rejects);
    town.now = Tick(100);
    let before = ALLOCATIONS.with(Cell::get);
    let mut accepted = 0;
    for tick in 0..100 {
        town.now += 1;
        for client in [ANA, BEN, CLEO] {
            // One of them teleports now and then.
            let metres = if client == CLEO && tick % 20 == 0 {
                50.0
            } else {
                0.0
            };
            let entity = town.ped(client);
            let [x, y, z] = town.world.position(entity).expect("live");
            let update = Update {
                client,
                entity,
                claim: StateClaim {
                    position: Some([x + metres, y, z]),
                    ..StateClaim::default()
                },
                tick: town.now,
            };
            let (world, table) = (&mut town.world, &mut town.table);
            let verdict = validator.receive(world, table, &update, town.now, &mut town.notices);
            accepted += u32::from(verdict == Verdict::Accept);
        }
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert_eq!((accepted, rejects.get(), allocations), (295, 5, 0));
}

#[test]
fn no_alloc_when_messages_are_refused() {
    let rejects = Registry::new().counter("rejects").expect("new registry");
    let mut validator = Validator::new(Limits::default(), rejects);
    let mut intake = Intake::new(&Limits::default(), Tick(0));
    let request = ControlMessage::SeatRequest {
        vehicle: 1,
        seat: Seat::Driver,
    };
    let server_only = ControlMessage::EntityExit { entity: 1 };
    let before = ALLOCATIONS.with(Cell::get);
    let mut refused = 0;
    for tick in 0..100 {
        let now = Tick(tick);
        let screened = [
            intake.control(&request, now),
            intake.control(&server_only, now),
            intake.flooded(now),
        ];
        for screened in screened {
            if let Screened::Refuse(reason) = screened {
                validator.refuse(ANA, now, reason);
                refused += 1;
            }
        }
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert_eq!(rejects.get(), refused);
    assert!(refused > 100, "{refused}");
    assert_eq!(allocations, 0);
}

#[test]
fn no_alloc_in_the_selection_of_a_set() {
    let mut town = Town::new();
    for index in 0..200 {
        let kind = [EntityKind::Ped, EntityKind::Vehicle][index % 2];
        let position = [index as f32 * 0.5 - 50.0, 5.0, 0.0];
        town.world.spawn(kind, 1, position, 0.0, 0).expect("room");
    }
    // Nearer to the player, in another bucket, and many times what a set holds.
    for index in 0..600 {
        let position = [index as f32 * 0.1 - 30.0, 0.0, 0.0];
        let spawned = town.world.spawn(EntityKind::Ped, 1, position, 0.0, 7);
        spawned.expect("room");
    }
    let mut occupants = Occupants::default();
    occupants.refresh(&town.world);
    let mut set = InterestSet::new(&SnapshotConfig::default(), InterestConfig::default());
    let mut viewer = town.players[0];
    let before = ALLOCATIONS.with(Cell::get);
    let mut changes = 0;
    for step in 0..100 {
        viewer.focus = Focus::Camera([step as f32 - 50.0, 0.0, 0.0]);
        let diff = set.select(&town.world, &occupants, &viewer);
        changes += diff.entered.len() + diff.left.len();
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert!(changes > 100, "{changes}");
    assert_eq!(allocations, 0);
}

/// Cars come and go around a player who asks for more of them than it may have.
#[test]
fn no_alloc_when_entities_come_and_go() {
    let mut town = Town::new();
    let registry = Registry::new();
    let counter = |name| registry.counter(name).expect("new registry");
    let config = CreateConfig {
        allow_client_create: true,
        client_interval_ticks: 2,
        ..CreateConfig::default()
    };
    let models = ModelList::new([("car".to_owned(), 7)], None);
    let mut creator = Creator::new(config, models, counter("denied"), counter("spawned"));
    let snapshot = SnapshotConfig::default();
    let mut set = InterestSet::new(&snapshot, InterestConfig::default());
    let (mut handles, mut ring) = (HandleTable::new(), BaselineRing::new(&snapshot));
    let mut occupants = Occupants::default();
    let viewer = town.players[0];
    let car = Creation {
        kind: EntityKind::Vehicle,
        model: 7,
        position: [5.0, 5.0, 0.0],
        heading: 0.0,
        bucket: 0,
    };
    let mut pass = |town: &mut Town| {
        town.now += 1;
        let (world, out) = (&mut town.world, &mut town.notices);
        let placed = creator.create(world, &car).expect("room");
        let asked = creator.request(world, &viewer, &car, town.now, out);
        occupants.refresh(world);
        for gone in [None, asked, Some(placed)] {
            if let Some(entity) = gone {
                assert!(world.despawn(entity));
            }
            set.select(world, &occupants, &viewer);
            set.announce(world, viewer.client, &mut handles, &mut ring, out);
        }
        let told = out.len();
        out.clear();
        told
    };
    // The first pass makes the grid cell and the slots.
    pass(&mut town);
    pass(&mut town);

    let before = ALLOCATIONS.with(Cell::get);
    let notices: usize = (0..100).map(|_| pass(&mut town)).sum();
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    // Every other request comes too early: two cars in and out, or one and a refusal.
    assert_eq!((notices, allocations), (350, 0));
}
