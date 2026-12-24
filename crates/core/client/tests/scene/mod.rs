//! A client, and a server that says what the test wants.

#![allow(dead_code, reason = "each test uses its part")]

use std::sync::Arc;

use sixm_client_core::{Change, FrameMoves, Session};
use sixm_common::{EntityId, Tick};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{EntityHandle, Game, ModelKey, Vec3, World};
use sixm_proto::control::EntityKind;
use sixm_proto::{
    EchoEncoder, EchoHeader, HandleTable, MAX_DATAGRAM_PAYLOAD, MovementState, Occupancy, PedFlags,
    PedState, SnapshotEncoder, SnapshotHeader, SnapshotSeq, VehicleFlags, VehicleState, Welcome,
};
use sixm_sync::EntityState;
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};

pub const TICK_US: i64 = 33_333;
const PED: ModelKey = ModelKey(7);
pub const NOWHERE: Vec3 = Vec3 {
    x: 0.0,
    y: 0.0,
    z: 0.0,
};

/// Both ends.
pub struct Scene {
    pub clock: Arc<VirtualClock>,
    pub game: FakeGame,
    pub session: Session,
    /// The handles as the server gives them, in step with those of the client.
    pub handles: HandleTable,
    pub tick: u32,
}

impl Scene {
    pub fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        Self {
            game: FakeGame::new(Arc::clone(&clock) as _, PED, NOWHERE),
            session: Session::new(&welcome(), MonotonicUs(0)),
            handles: HandleTable::new(),
            clock,
            tick: 0,
        }
    }

    pub fn world(&self) -> &dyn World {
        self.game.world()
    }

    /// The server announces an entity.
    pub fn announce(&mut self, index: u32, kind: EntityKind) -> EntityId {
        self.announce_as(EntityId::new(index, 1).expect("an id"), kind, 1)
    }

    pub fn announce_as(&mut self, entity: EntityId, kind: EntityKind, model: u64) -> EntityId {
        self.handles.handle_for(entity).expect("room");
        self.session.spawned(entity, kind, model).expect("room");
        entity
    }

    /// The server says that an entity is gone.
    pub fn exit(&mut self, entity: EntityId) {
        self.handles.free(entity);
        self.session.exited(entity);
    }

    /// What an entity is in the game.
    pub fn there(&self, entity: EntityId) -> Option<EntityHandle> {
        self.session.remote().handle(entity)
    }

    pub fn changes(&mut self) -> Vec<Change> {
        self.session.changes().collect()
    }

    /// Like [`receive`](Self::receive), and then a frame.
    pub fn tick(
        &mut self,
        peds: &[(EntityId, PedState)],
        cars: &[(EntityId, VehicleState)],
    ) -> FrameMoves {
        self.receive(peds, cars);
        self.game.advance();
        let now = self.clock.monotonic_us();
        self.session.show(Some(self.game.world()), now)
    }

    /// One tick later, a snapshot with these states arrives.
    pub fn receive(&mut self, peds: &[(EntityId, PedState)], cars: &[(EntityId, VehicleState)]) {
        self.clock.advance(TICK_US);
        self.tick += 1;
        let datagram = self.snapshot(self.tick, peds, cars);
        let now = self.clock.monotonic_us();
        self.session.receive(&datagram, now).expect("readable");
    }

    /// One datagram of the snapshot of `tick`.
    pub fn snapshot(
        &self,
        tick: u32,
        peds: &[(EntityId, PedState)],
        cars: &[(EntityId, VehicleState)],
    ) -> Vec<u8> {
        let header = SnapshotHeader {
            tick: Tick(tick),
            seq: SnapshotSeq(tick as u16),
            baseline: None,
            part: 0,
            is_last: true,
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
        out.finish().expect("a datagram").to_vec()
    }

    /// An echo of the tick arrives: this client simulates the entity.
    pub fn echo(&mut self, entity: EntityId, state: &EntityState) {
        let header = EchoHeader {
            tick: Tick(self.tick),
            ack_snapshot_seq: SnapshotSeq(0),
            ack_input_seq: 0,
        };
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let mut out = EchoEncoder::new(&mut buffer, &header).expect("room");
        let handle = self.handles.lookup(entity).expect("announced");
        let written = match state {
            EntityState::Ped(ped) => out.write_ped(handle, ped, None).map(|it| it.is_some()),
            EntityState::Vehicle(car) => {
                out.write_vehicle(handle, car, None).map(|it| it.is_some())
            }
        };
        assert!(written.expect("in range"));
        let datagram = out.finish().expect("a datagram");
        let now = self.clock.monotonic_us();
        self.session.receive(datagram, now).expect("readable");
    }

    pub fn place(&self, handle: EntityHandle) -> (Vec3, f32) {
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

/// What the server of the scene says first.
pub fn welcome() -> Welcome {
    Welcome {
        session: 1,
        server_tick: 0,
        tick_hz: 30,
        snapshot_hz: 30,
        n_ped: 8,
        n_vehicle: 8,
        interp_delay_ms: 100,
        datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
        routing_bucket: 0,
    }
}

pub fn ped(x: f32) -> PedState {
    PedState {
        position: [x, 5.0, 30.0],
        yaw: std::f32::consts::FRAC_PI_2,
        movement: MovementState::Run,
        speed: 5.0,
        health: 100,
        flags: PedFlags::ON_FOOT,
    }
}

pub fn car(x: f32) -> VehicleState {
    VehicleState {
        position: [x, 0.0, 30.0],
        rotation: [std::f32::consts::PI, 0.1, 0.1],
        velocity: [0.0; 3],
        flags: VehicleFlags::ENGINE_ON,
        occupancy: Occupancy::EMPTY,
    }
}
