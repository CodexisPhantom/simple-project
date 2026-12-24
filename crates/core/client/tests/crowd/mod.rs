//! A client that sees as many others as it ever does: 64 peds and 16 vehicles, all moving.

use std::sync::Arc;

use sixm_client_core::{ClientFrame, FrameStats, GameEnd, Held, NetEnd, queues};
use sixm_common::{EntityId, Tick};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, ModelKey, Vec3};
use sixm_proto::control::EntityKind;
use sixm_proto::{
    ControlMessage, EchoEncoder, EchoHeader, HandleTable, MAX_DATAGRAM_PAYLOAD, MovementState,
    Occupancy, PedFlags, PedState, SnapshotEncoder, SnapshotHeader, SnapshotSeq, VehicleFlags,
    VehicleState, Welcome,
};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, VirtualClock};

const PEDS: u32 = 64;
const VEHICLES: u32 = 16;
const TICK_US: i64 = 33_333;

pub struct Crowd {
    pub clock: Arc<VirtualClock>,
    pub game: Arc<FakeGame>,
    pub frame: ClientFrame,
    net: NetEnd,
    queues: GameEnd,
    handles: HandleTable,
    tick: u32,
    seq: u16,
}

/// The own ped is 0, the other peds come next, then the vehicles.
pub fn id(index: u32) -> EntityId {
    EntityId::new(index, 1).expect("an id")
}

fn ped(x: f32, y: f32) -> PedState {
    PedState {
        position: [x, y, 30.0],
        yaw: 1.0,
        movement: MovementState::Run,
        speed: 5.0,
        health: 100,
        flags: PedFlags::ON_FOOT,
    }
}

impl Crowd {
    /// Everyone is in the game, and has been for a while.
    pub fn new(stopwatch: Arc<dyn Clock>) -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let welcome = Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: PEDS as u16,
            n_vehicle: VEHICLES as u16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        let at = Vec3 {
            x: 0.0,
            y: 0.0,
            z: 30.0,
        };
        let dropped = Registry::new().counter("dropped").expect("new registry");
        let (net, queues) = queues(dropped);
        let mut crowd = Self {
            game: Arc::new(FakeGame::new(Arc::clone(&clock) as _, ModelKey(7), at)),
            frame: ClientFrame::new(&welcome, Arc::clone(&clock) as _, stopwatch),
            clock,
            net,
            queues,
            handles: HandleTable::new(),
            tick: 0,
            seq: 0,
        };
        // The own ped is the first.
        for index in 0..=PEDS + VEHICLES {
            crowd.handles.handle_for(id(index)).expect("room");
            let kind = if index <= PEDS {
                EntityKind::Ped
            } else {
                EntityKind::Vehicle
            };
            let message = ControlMessage::EntitySpawned {
                entity: id(index).bits(),
                kind,
                model: 7,
            };
            assert!(crowd.net.message(crowd.clock.monotonic_us(), message));
        }
        for _ in 0..150 {
            crowd.arrive();
            crowd.frame();
        }
        let stats = {
            crowd.arrive();
            crowd.frame()
        };
        let all = (PEDS + VEHICLES) as usize;
        assert_eq!((stats.moves.shown, stats.moves.moved), (all, all));
        assert!(stats.sent.is_some());
        crowd
    }

    /// One tick later, an echo and a whole snapshot are there: more than comes in any real frame.
    pub fn arrive(&mut self) {
        self.clock.advance(TICK_US);
        self.tick += 1;
        self.game.advance();
        let now = self.clock.monotonic_us();
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let header = EchoHeader {
            tick: Tick(self.tick),
            ack_snapshot_seq: SnapshotSeq(self.seq),
            ack_input_seq: 0,
        };
        let mut out = EchoEncoder::new(&mut buffer, &header).expect("room");
        let own = self.handles.lookup(id(0)).expect("announced");
        out.write_ped(own, &ped(0.0, 0.0), None).expect("a ped");
        self.net.datagram(now, out.finish().expect("a datagram"));

        let mut index = 1;
        while index <= PEDS + VEHICLES {
            self.seq = self.seq.wrapping_add(1);
            let header = SnapshotHeader {
                tick: Tick(self.tick),
                seq: SnapshotSeq(self.seq),
                baseline: None,
                part: 0,
                is_last: true,
            };
            let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
            let mut out = SnapshotEncoder::new(&mut buffer, &header).expect("room");
            while index <= PEDS + VEHICLES {
                let handle = self.handles.lookup(id(index)).expect("announced");
                let (x, y) = (self.tick as f32 * 0.2, index as f32);
                let written = if index <= PEDS {
                    out.write_ped(handle, &ped(x, y), None)
                        .expect("a ped")
                        .is_some()
                } else {
                    let vehicle = VehicleState {
                        position: [x, y, 30.0],
                        rotation: [0.5, 0.1, 0.1],
                        velocity: [6.0, 0.0, 0.0],
                        flags: VehicleFlags::ENGINE_ON,
                        occupancy: Occupancy::EMPTY,
                    };
                    let written = out.write_vehicle(handle, &vehicle, None);
                    written.expect("a vehicle").is_some()
                };
                if !written {
                    break;
                }
                index += 1;
            }
            self.net.datagram(now, out.finish().expect("a datagram"));
        }
    }

    /// Runs one frame, and takes the update as the network thread does.
    pub fn frame(&mut self) -> FrameStats {
        let game = Arc::clone(&self.game);
        self.frame_in(&*game)
    }

    /// Like [`frame`](Self::frame), in another game than the fake one.
    pub fn frame_in(&mut self, game: &dyn Game) -> FrameStats {
        let held = Held::default();
        let stats = self.frame.advance(Some(game), &held, &mut self.queues);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        while self.net.try_next(&mut buffer).is_some() {}
        stats
    }
}
