//! The entities of other players in the game of a client (networking.md §9).

use std::sync::Arc;

use sixm_client_core::{FrameMoves, Session};
use sixm_common::{EntityId, Tick};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{
    EntityHandle, Game, Heading, ModelKey, PedRequest, SpawnStatus, Vec3, VehicleRequest, World,
};
use sixm_proto::control::EntityKind;
use sixm_proto::{
    EchoEncoder, EchoHeader, HandleTable, MAX_DATAGRAM_PAYLOAD, MovementState, Occupancy, PedFlags,
    PedState, SnapshotEncoder, SnapshotHeader, SnapshotSeq, VehicleFlags, VehicleState, Welcome,
};
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};

const TICK_US: i64 = 33_333;
const PED: ModelKey = ModelKey(7);
const NOWHERE: Vec3 = Vec3 {
    x: 0.0,
    y: 0.0,
    z: 0.0,
};

/// A client, and a server that says what the test wants.
struct Scene {
    clock: Arc<VirtualClock>,
    game: FakeGame,
    session: Session,
    /// The handles as the server gives them, in step with those of the client.
    handles: HandleTable,
    tick: u32,
}

impl Scene {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let welcome = Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 30,
            n_ped: 8,
            n_vehicle: 8,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        Self {
            game: FakeGame::new(Arc::clone(&clock) as _, PED, NOWHERE),
            session: Session::new(&welcome, MonotonicUs(0)),
            handles: HandleTable::new(),
            clock,
            tick: 0,
        }
    }

    fn world(&self) -> &dyn World {
        self.game.world()
    }

    /// The server announces an entity.
    fn announce(&mut self, index: u32, kind: EntityKind) -> EntityId {
        let entity = EntityId::new(index, 1).expect("an id");
        self.handles.handle_for(entity).expect("room");
        self.session.spawned(entity, kind, 1).expect("room");
        entity
    }

    /// The entity appears in the game.
    fn spawn(&mut self, entity: EntityId, kind: EntityKind) -> EntityHandle {
        let (model, position, heading) = (ModelKey(1), NOWHERE, Heading(0.0));
        let world = self.game.world();
        let id = match kind {
            EntityKind::Ped => world.spawn_ped(PedRequest {
                model,
                position,
                heading,
            }),
            EntityKind::Vehicle => world.spawn_vehicle(VehicleRequest {
                model,
                position,
                heading,
            }),
        };
        let id = id.expect("a spawn");
        self.game.advance();
        let SpawnStatus::Done(handle) = self.world().spawn_status(id) else {
            panic!("not there after a frame");
        };
        assert!(self.session.bind(entity, handle));
        handle
    }

    /// One tick: a snapshot with these states arrives, then a frame is shown.
    fn tick(
        &mut self,
        peds: &[(EntityId, PedState)],
        cars: &[(EntityId, VehicleState)],
    ) -> FrameMoves {
        self.clock.advance(TICK_US);
        self.tick += 1;
        let header = SnapshotHeader {
            tick: Tick(self.tick),
            seq: SnapshotSeq(self.tick as u16),
            baseline: None,
        };
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let mut out = SnapshotEncoder::new(&mut buffer, &header).expect("room");
        for (entity, ped) in peds {
            let handle = self.handles.lookup(*entity).expect("announced");
            out.write_ped(handle, ped, None).expect("a ped");
        }
        for (entity, car) in cars {
            let handle = self.handles.lookup(*entity).expect("announced");
            out.write_vehicle(handle, car, None).expect("a vehicle");
        }
        let datagram = out.finish().expect("a datagram");
        let now = self.clock.monotonic_us();
        self.session.receive(datagram, now).expect("readable");
        self.session.show(Some(self.game.world()), now)
    }

    fn place(&self, handle: EntityHandle) -> (Vec3, f32) {
        let world = self.world();
        let (position, heading) = match world.ped(handle) {
            Ok(ped) => (ped.position(), ped.heading()),
            Err(_) => {
                let vehicle = world.vehicle(handle).expect("a ped or a vehicle");
                (vehicle.position(), vehicle.heading())
            }
        };
        (position.expect("live"), heading.expect("live").0)
    }
}

fn ped(x: f32) -> PedState {
    PedState {
        position: [x, 5.0, 30.0],
        yaw: std::f32::consts::FRAC_PI_2,
        movement: MovementState::Run,
        speed: 5.0,
        health: 100,
        flags: PedFlags::ON_FOOT,
    }
}

/// The delay is three ticks: what the game shows is where the others were then.
#[test]
fn peds_and_vehicles_move_where_the_server_had_them() {
    let mut scene = Scene::new();
    let walker = scene.announce(1, EntityKind::Ped);
    let car = scene.announce(2, EntityKind::Vehicle);
    let [walker_there, car_there] = [(walker, EntityKind::Ped), (car, EntityKind::Vehicle)]
        .map(|(entity, kind)| scene.spawn(entity, kind));
    let mut last = FrameMoves::default();
    for tick in 1..=20 {
        let x = tick as f32;
        let driving = VehicleState {
            position: [-2.0 * x, 0.0, 30.0],
            rotation: [std::f32::consts::PI, 0.1, 0.1],
            velocity: [-60.0, 0.0, 0.0],
            flags: VehicleFlags::ENGINE_ON,
            occupancy: Occupancy::EMPTY,
        };
        last = scene.tick(&[(walker, ped(x))], &[(car, driving)]);
    }
    assert_eq!((last.shown, last.moved), (2, 2));
    assert_eq!((last.stalled, last.refused), (0, 0));
    assert!(last.depth >= Some(3), "{last:?}");
    let (position, heading) = scene.place(walker_there);
    assert!((position.x - 17.0).abs() < 0.05, "{position:?}");
    assert!((position.y - 5.0).abs() < 0.05, "{position:?}");
    assert!((heading - 90.0).abs() < 0.5, "{heading}");
    let (position, heading) = scene.place(car_there);
    assert!((position.x + 34.0).abs() < 0.05, "{position:?}");
    assert!((heading - 180.0).abs() < 0.5, "{heading}");
    // The position log needs what was shown, and for which tick.
    let shown: Vec<_> = scene.session.remote().shown().collect();
    assert_eq!(shown.len(), 2);
    for (_, shown) in shown {
        let ticks = shown.at.since(Tick(17));
        assert!(ticks.abs() < 0.05, "{ticks} ticks off");
    }
}

#[test]
fn a_ped_in_a_vehicle_is_not_moved() {
    let mut scene = Scene::new();
    let rider = scene.announce(1, EntityKind::Ped);
    let there = scene.spawn(rider, EntityKind::Ped);
    let seated = PedState {
        flags: PedFlags::ATTACHED,
        ..ped(9.0)
    };
    let moves = scene.tick(&[(rider, seated)], &[]);
    assert_eq!((moves.shown, moves.moved), (1, 0));
    assert_eq!(scene.place(there).0, NOWHERE);
}

#[test]
fn an_entity_that_is_not_in_the_game_is_followed_and_not_moved() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Ped);
    let moves = scene.tick(&[(entity, ped(1.0))], &[]);
    assert_eq!((moves.shown, moves.moved, moves.refused), (1, 0, 0));

    let there = scene.spawn(entity, EntityKind::Ped);
    assert_eq!(scene.tick(&[(entity, ped(1.0))], &[]).moved, 1);
    scene.world().delete(there).expect("live");
    let moves = scene.tick(&[(entity, ped(1.0))], &[]);
    assert_eq!((moves.moved, moves.refused), (0, 1), "the game lost it");

    assert_eq!(scene.session.exited(entity), Some(there));
    assert!(!scene.session.bind(entity, there), "it left");
    assert_eq!(scene.tick(&[], &[]), FrameMoves::default());
}

/// What comes back in an echo is simulated here: showing it 100 ms in the past would pull it back.
#[test]
fn an_entity_simulated_here_is_left_alone() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Vehicle);
    let there = scene.spawn(entity, EntityKind::Vehicle);
    let car = VehicleState {
        position: [50.0, 0.0, 30.0],
        rotation: [0.0; 3],
        velocity: [0.0; 3],
        flags: VehicleFlags::ENGINE_ON,
        occupancy: Occupancy::EMPTY,
    };
    assert_eq!(scene.tick(&[], &[(entity, car)]).moved, 1);

    let header = EchoHeader {
        tick: Tick(scene.tick),
        ack_snapshot_seq: SnapshotSeq(0),
        ack_input_seq: 0,
    };
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let mut out = EchoEncoder::new(&mut buffer, &header).expect("room");
    let handle = scene.handles.lookup(entity).expect("announced");
    out.write_vehicle(handle, &car, None).expect("a vehicle");
    let datagram = out.finish().expect("a datagram");
    let now = scene.clock.monotonic_us();
    scene.session.receive(datagram, now).expect("readable");
    let vehicle = scene.world().vehicle(there).expect("live");
    vehicle.set_position(NOWHERE).expect("live");
    let moves = scene.session.show(Some(scene.game.world()), now);
    assert_eq!(moves, FrameMoves::default());
    assert_eq!(scene.place(there).0, NOWHERE);
}
