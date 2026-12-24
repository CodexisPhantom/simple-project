//! The selection rules of networking.md §8.

mod scene;

use scene::{Client, named};
use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::{ControlMessage, HandleTable};
use sixm_sync::{
    BaselineRing, InterestConfig, InterestDiff, InterestSet, Occupants, SnapshotConfig, States,
    View, spawn_ped,
};
use sixm_world::{
    EntityKind, Focus, MovementState, Owner, Ownership, PlayerRecord, Seat, StateClaim, World,
};

/// A player at the origin, and whoever a test puts around it.
struct Crowd {
    world: World,
    occupants: Occupants,
    viewer: PlayerRecord,
    set: InterestSet,
}

impl Crowd {
    fn new() -> Self {
        Self::of(SnapshotConfig::default())
    }

    fn of(snapshot: SnapshotConfig) -> Self {
        let mut world = World::new();
        let mut viewer = PlayerRecord::new(ClientId(1), SessionId(1), [0.0; 3]);
        spawn_ped(&mut world, &mut viewer, 1).expect("room");
        Self {
            world,
            occupants: Occupants::default(),
            viewer,
            set: InterestSet::new(&snapshot, InterestConfig::default()),
        }
    }

    fn ped(&self) -> EntityId {
        self.viewer.ped.expect("spawned")
    }

    fn spawn(&mut self, kind: EntityKind, x: f32, bucket: u16) -> EntityId {
        self.world
            .spawn(kind, 1, [x, 0.0, 0.0], 0.0, bucket)
            .expect("room")
    }

    fn ped_at(&mut self, x: f32) -> EntityId {
        self.spawn(EntityKind::Ped, x, 0)
    }

    fn place(&mut self, entity: EntityId, position: [f32; 3]) {
        let claim = StateClaim {
            position: Some(position),
            ..StateClaim::default()
        };
        self.world.apply(entity, &claim, Tick(1)).expect("live");
    }

    fn select(&mut self) -> InterestDiff {
        self.occupants.refresh(&self.world);
        self.set
            .select(&self.world, &self.occupants, &self.viewer)
            .clone()
    }

    fn sees(&self, entity: EntityId) -> bool {
        self.set.members().contains(&entity)
    }

    fn count(&self, kind: EntityKind) -> usize {
        let of_kind = |entity: &&EntityId| self.world.kind(**entity) == Some(kind);
        self.set.members().iter().filter(of_kind).count()
    }
}

#[test]
fn always_include() {
    let mut town = Crowd::new();
    // A crowd that would fill the set, around a camera far from everything the player has.
    for index in 0..100 {
        town.ped_at(5_000.0 + index as f32 * 0.1);
        town.spawn(EntityKind::Vehicle, 5_000.0 + index as f32 * 0.1, 0);
    }
    town.viewer.focus = Focus::Camera([5_000.0, 0.0, 0.0]);
    let (bus, own_car) = (
        town.spawn(EntityKind::Vehicle, 0.0, 0),
        town.spawn(EntityKind::Vehicle, -900.0, 0),
    );
    let (driver, passenger) = (town.ped_at(0.0), town.ped_at(0.0));
    let ped = town.ped();
    for (rider, seat) in [
        (driver, Seat::Driver),
        (passenger, Seat::RearLeft),
        (ped, Seat::RearRight),
    ] {
        town.world.attach(rider, bus, seat).expect("seat");
    }
    let mine = Owner::Client(town.viewer.client);
    town.world
        .set_ownership(own_car, mine, Ownership::Held)
        .expect("live");

    town.select();
    let involved = [ped, bus, driver, passenger, own_car];
    let first = &town.set.members()[..involved.len()];
    assert!(
        involved.iter().all(|entity| first.contains(entity)),
        "{first:?}"
    );
    assert_eq!(town.count(EntityKind::Ped), 64);
    assert_eq!(town.count(EntityKind::Vehicle), 16);

    // They count, even when there is no room for anything else.
    let mut town = Crowd::of(SnapshotConfig {
        n_ped: 0,
        ..SnapshotConfig::default()
    });
    let stranger = town.ped_at(1.0);
    town.select();
    assert!(town.sees(town.ped()) && !town.sees(stranger));
}

/// v1 has one bucket; the others are for M6.
#[test]
fn bucket_filter() {
    let mut town = Crowd::new();
    // Nearer than everyone in the bucket of the player, and more than a set holds.
    for index in 0..150 {
        town.spawn(EntityKind::Ped, index as f32 * 0.01, 7);
    }
    let same = [town.ped_at(50.0), town.ped_at(60.0)];
    town.select();
    assert_eq!(town.set.members(), [town.ped(), same[0], same[1]]);
}

#[test]
fn nearest_deterministic() {
    let mut town = Crowd::new();
    // Two rings of forty peds each, all of a ring equally far.
    let mut spawn_ring = |radius: f32| -> Vec<_> {
        (0..40)
            .map(|index| {
                let ped = town.ped_at(0.0);
                let position = if index % 2 == 0 {
                    [radius, 0.0, 0.0]
                } else {
                    [0.0, -radius, 0.0]
                };
                town.place(ped, position);
                ped
            })
            .collect()
    };
    let (far, near) = (spawn_ring(20.0), spawn_ring(10.0));
    town.select();
    let expected: Vec<_> = std::iter::once(town.ped())
        .chain(near)
        .chain(far[..23].iter().copied())
        .collect();
    assert_eq!(town.set.members(), expected);
    for _ in 0..20 {
        assert_eq!(town.select(), InterestDiff::default());
        assert_eq!(town.set.members(), expected);
    }
}

#[test]
fn hysteresis() {
    // Without a crowd the radius is the 100 m of a grid cell.
    let mut town = Crowd::new();
    let walker = town.ped_at(101.0);
    for (x, seen) in [
        (101.0, false),
        (99.0, true),
        (101.0, true),
        (119.0, true),
        (121.0, false),
        (119.0, false),
        (101.0, false),
        (99.0, true),
    ] {
        town.place(walker, [x, 0.0, 0.0]);
        town.select();
        assert_eq!(town.sees(walker), seen, "at {x} m");
    }

    // With one, it is the distance of the last that fits: here 10 m, for the viewer and one more.
    let mut town = Crowd::of(SnapshotConfig {
        n_ped: 2,
        ..SnapshotConfig::default()
    });
    let (member, rival) = (town.ped_at(10.0), town.ped_at(50.0));
    town.select();
    for (x, wins) in [
        (9.0, false),
        (8.4, false),
        (8.3, true),
        (9.0, true),
        (11.9, true),
        (12.1, false),
    ] {
        town.place(rival, [x, 0.0, 0.0]);
        town.select();
        assert_eq!(
            (town.sees(rival), town.sees(member)),
            (wins, !wins),
            "at {x} m"
        );
    }
}

#[test]
fn set_recomputed_at_5hz() {
    let town = Crowd::new();
    let mut per_tick = [0; 6];
    for client in 0..12 {
        let due: Vec<_> = (0..30)
            .filter(|&tick| town.set.is_due(ClientId(client), Tick(tick)))
            .collect();
        assert_eq!(due.len(), 5, "client {client}");
        assert!(due.windows(2).all(|pair| pair[1] - pair[0] == 6));
        per_tick[due[0] as usize] += 1;
    }
    assert_eq!(per_tick, [2; 6], "the clients are spread");

    let mut town = Crowd::new();
    let stranger = town.ped_at(5.0);
    let ped = town.ped();
    assert_eq!(town.select().entered, [ped, stranger]);
    assert_eq!(town.select(), InterestDiff::default());
    // Movement inside the set changes nothing either.
    town.place(stranger, [50.0, 0.0, 0.0]);
    assert_eq!(town.select(), InterestDiff::default());
}

/// The list of what clients simulate is made once per tick. One kept from before would miss an
/// entity that is theirs since, or keep one that is not.
#[test]
fn what_a_client_simulates_is_as_of_this_selection() {
    let mut town = Crowd::new();
    let mine = Owner::Client(town.viewer.client);
    // Too far to be selected for any other reason.
    let car = town.spawn(EntityKind::Vehicle, -900.0, 0);
    town.select();
    assert!(!town.sees(car));

    town.world
        .set_ownership(car, mine, Ownership::Held)
        .expect("live");
    town.select();
    assert!(town.sees(car), "given to the client");

    town.world
        .set_ownership(car, Owner::Client(ClientId(2)), Ownership::Held)
        .expect("live");
    town.select();
    assert!(!town.sees(car), "given to another");

    town.world
        .set_ownership(car, mine, Ownership::Held)
        .expect("live");
    town.select();
    assert!(town.world.despawn(car));
    // In the slot the first one left, before the list is made again.
    let next = town.spawn(EntityKind::Vehicle, -900.0, 0);
    town.world
        .set_ownership(next, mine, Ownership::Held)
        .expect("live");
    town.select();
    assert!(!town.sees(car) && town.sees(next), "replaced in one tick");
}

#[test]
fn an_entity_that_left_the_world_leaves_the_set() {
    let mut town = Crowd::new();
    let gone = town.ped_at(5.0);
    town.select();
    town.world.despawn(gone);
    // Its slot is used again: that is somebody else.
    let next = town.ped_at(5.0);
    assert_eq!(next.index(), gone.index());
    let expected = InterestDiff {
        entered: vec![next],
        left: vec![gone],
    };
    assert_eq!(town.select(), expected);
}

/// The snapshot of a player with `snapshot` settings in the middle of 300 peds and 60 vehicles.
fn saturated_bytes(snapshot: SnapshotConfig) -> (usize, usize) {
    let mut town = Crowd::of(snapshot);
    for index in 0..300 {
        if index % 5 == 0 {
            town.spawn(EntityKind::Vehicle, 0.0, 0);
        }
        let ped = town.ped_at(0.0);
        town.place(ped, [index as f32 * 0.2 - 30.0, 3.0, 0.0]);
    }
    let mut handles = HandleTable::new();
    for entity in town.select().entered {
        handles.handle_for(entity).expect("room");
    }
    let mut client = Client::new(&snapshot);
    let mut stats = Default::default();
    for (step, movement) in [(1, MovementState::Run), (2, MovementState::Walk)] {
        for entity in town.set.members().to_vec() {
            let [x, y, z] = town.world.position(entity).expect("live");
            let ped = town.world.kind(entity) == Some(EntityKind::Ped);
            let claim = StateClaim {
                position: Some([x, y + 0.1, z]),
                rotation: Some([f32::from(step), 0.0, 0.0]),
                velocity: Some([f32::from(step), 0.0, 0.0]),
                speed: Some(f32::from(step)),
                movement: Some(movement),
                flags: (!ped).then_some(step),
                ..StateClaim::default()
            };
            town.world
                .apply(entity, &claim, Tick(step.into()))
                .expect("live");
        }
        town.occupants.refresh(&town.world);
        let mut states = States::default();
        states.refresh(&town.world);
        let view = View {
            states: &states,
            occupants: &town.occupants,
            entities: &named(town.set.members(), &handles),
            handles: &handles,
        };
        stats = client.snapshot(Tick(step.into()), &view, |_| {});
        client.ack(client.last);
    }
    (stats.records, (80 + stats.record_bits as usize).div_ceil(8))
}

#[test]
fn saturated_bandwidth() {
    let default = SnapshotConfig::default();
    assert_eq!(saturated_bytes(default), (80, 938));
    // Half the peds: 32 records of 83 bits less.
    let half = SnapshotConfig {
        n_ped: 32,
        ..default
    };
    assert_eq!(saturated_bytes(half), (48, 938 - 32 * 83 / 8));
}

/// Two players pass each other at 1 m, in a crowd that fills the set.
#[test]
fn crossing_paths_does_not_flap() {
    let mut town = Crowd::of(SnapshotConfig {
        n_ped: 16,
        ..SnapshotConfig::default()
    });
    for index in 0..40 {
        let ped = town.ped_at(0.0);
        town.place(
            ped,
            [
                (index % 8) as f32 * 9.0 - 32.0,
                (index / 8) as f32 * 9.0 - 18.0,
                0.0,
            ],
        );
    }
    let other = town.ped_at(0.0);
    let (mut entered, mut left) = (0, 0);
    for tick in 0..200_u32 {
        let x = tick as f32 * 0.25 - 25.0;
        // A step to the side and back, as noise.
        let noise = if tick % 2 == 0 { 0.2 } else { 0.0 };
        let ped = town.ped();
        town.place(ped, [x, noise, 0.0]);
        town.place(other, [-x, 1.0 - noise, 0.0]);
        if town.set.is_due(town.viewer.client, Tick(tick)) {
            let diff = town.select();
            entered += u32::from(diff.entered.contains(&other));
            left += u32::from(diff.left.contains(&other));
        }
    }
    assert_eq!((entered, left), (1, 1));
}

/// A client that repeats what it is told in a handle table of its own.
struct Told {
    handles: HandleTable,
    ring: BaselineRing,
    mirror: HandleTable,
}

impl Told {
    fn new(limit: usize) -> Self {
        Self {
            handles: HandleTable::with_limit(limit),
            ring: BaselineRing::new(&SnapshotConfig::default()),
            mirror: HandleTable::new(),
        }
    }

    /// Selects, announces, and returns the entities that came and went.
    fn hear(&mut self, crowd: &mut Crowd) -> (Vec<EntityId>, Vec<EntityId>) {
        crowd.select();
        let (mut out, client) = (Vec::new(), crowd.viewer.client);
        let (handles, ring) = (&mut self.handles, &mut self.ring);
        crowd
            .set
            .announce(&crowd.world, client, handles, ring, &mut out);
        let (mut came, mut went) = (Vec::new(), Vec::new());
        for notice in out {
            assert_eq!(notice.client, client);
            match notice.message {
                ControlMessage::EntitySpawned { entity, model, .. } => {
                    let entity = EntityId::from_bits(entity);
                    assert_eq!(crowd.world.model(entity), Some(model));
                    self.mirror.handle_for(entity).expect("room");
                    came.push(entity);
                }
                ControlMessage::EntityExit { entity } => {
                    let entity = EntityId::from_bits(entity);
                    self.mirror.free(entity).expect("a known entity");
                    went.push(entity);
                }
                other => panic!("{other:?}"),
            }
        }
        for &entity in crowd.set.members() {
            assert_eq!(self.mirror.lookup(entity), self.handles.lookup(entity));
        }
        (came, went)
    }
}

#[test]
fn a_client_is_told_who_comes_and_goes() {
    let mut town = Crowd::new();
    let car = town.spawn(EntityKind::Vehicle, 10.0, 0);
    let ped = town.ped();
    let mut client = Told::new(HandleTable::CAPACITY);
    assert_eq!(client.hear(&mut town), (vec![ped, car], vec![]));
    assert_eq!(client.hear(&mut town), (vec![], vec![]), "told once");

    town.place(car, [5_000.0, 0.0, 0.0]);
    assert_eq!(client.hear(&mut town), (vec![], vec![car]));
    town.place(car, [10.0, 0.0, 0.0]);
    assert_eq!(client.hear(&mut town), (vec![car], vec![]), "told again");

    // Another car takes the slot of the one that is gone.
    town.world.despawn(car);
    let next = town.spawn(EntityKind::Vehicle, 10.0, 0);
    assert_eq!(next.index(), car.index());
    assert_eq!(client.hear(&mut town), (vec![next], vec![car]));
}

#[test]
fn an_entity_waits_for_a_free_handle() {
    let mut town = Crowd::new();
    let first = town.spawn(EntityKind::Vehicle, 10.0, 0);
    let second = town.spawn(EntityKind::Vehicle, 20.0, 0);
    let ped = town.ped();
    let mut client = Told::new(2);
    assert_eq!(client.hear(&mut town), (vec![ped, first], vec![]));
    town.world.despawn(first);
    assert_eq!(client.hear(&mut town), (vec![second], vec![first]));
}

/// No record goes out for an entity before the message that names it.
#[test]
fn snapshots_hold_only_announced_entities() {
    let mut town = Crowd::new();
    let car = town.spawn(EntityKind::Vehicle, 10.0, 0);
    let mut told = Told::new(HandleTable::CAPACITY);
    town.select();
    let mut client = Client::new(&SnapshotConfig::default());
    let mut records = |town: &Crowd, handles: &HandleTable| {
        let mut states = States::default();
        states.refresh(&town.world);
        let view = View {
            states: &states,
            occupants: &town.occupants,
            entities: &named(town.set.members(), handles),
            handles,
        };
        let stats = client.snapshot(Tick(1), &view, |_| {});
        (stats.records, stats.unknown)
    };
    assert_eq!(records(&town, &told.handles), (0, 2));
    assert_eq!(told.hear(&mut town).0, [town.ped(), car]);
    assert_eq!(records(&town, &told.handles), (2, 0));
}
