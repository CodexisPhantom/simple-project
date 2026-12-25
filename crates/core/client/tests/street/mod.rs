//! Players with their games on a real server, which has a parked car. The ways between them take as
//! long as the test wants.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use sixm_client_core::{ClientFrame, FrameStats, Held, Link, LogInfo, PositionLogs, SeatState};
use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{EntityHandle, Game, ModelKey, Player as _, Vec3};
use sixm_proto::control::Seat;
use sixm_proto::{
    Baseline, ControlMessage, MAX_DATAGRAM_PAYLOAD, PedState, Record, StateUpdateDecoder,
    VehicleState, Welcome,
};
use sixm_sync::{
    CreateConfig, Creator, EntityState, ModelList, OwnershipConfig, Players, PlayersConfig,
};
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};
use sixm_world::{EntityKind, World};

pub const TICK_US: i64 = 33_333;
pub const TICK_S: f32 = 0.033_333;

/// Made up: nobody measured the seats yet.
pub const SEATS: [[f32; 3]; 4] = [
    [-0.4, 0.2, 0.3],
    [0.4, 0.2, 0.3],
    [-0.4, -0.8, 0.3],
    [0.4, -0.8, 0.3],
];

enum Parcel {
    Message(ControlMessage),
    Datagram(Vec<u8>),
}

/// What is on its way, with the tick it arrives in.
#[derive(Default)]
struct Way(VecDeque<(u32, Parcel)>);

impl Way {
    fn send(&mut self, arrives: u32, parcel: Parcel) {
        self.0.push_back((arrives, parcel));
    }

    fn next(&mut self, now: u32) -> Option<Parcel> {
        self.0.front().filter(|(at, _)| *at <= now)?;
        self.0.pop_front().map(|(_, parcel)| parcel)
    }
}

/// The two ways of one player.
#[derive(Default)]
struct Ways {
    inbound: Way,
    outbound: Way,
    now: u32,
    /// Ticks each of them takes.
    delay: u32,
    /// And how much longer the control stream takes to the player.
    stream_delay: u32,
    now_us: i64,
}

impl Link for Ways {
    fn deliver(&mut self, frame: &mut ClientFrame) {
        let at = MonotonicUs(self.now_us);
        while let Some(parcel) = self.inbound.next(self.now) {
            match parcel {
                Parcel::Message(message) => frame.on_control(&message, at),
                Parcel::Datagram(datagram) => frame.on_datagram(&datagram, at),
            }
        }
    }

    fn send_update(&mut self, _now: MonotonicUs, update: &[u8]) {
        let parcel = Parcel::Datagram(update.to_vec());
        self.outbound.send(self.now + self.delay, parcel);
    }

    fn send_message(&mut self, message: ControlMessage) {
        let parcel = Parcel::Message(message);
        self.outbound.send(self.now + self.delay, parcel);
    }
}

pub struct Player {
    id: ClientId,
    pub game: FakeGame,
    pub frame: ClientFrame,
    ways: Ways,
    pub stats: FrameStats,
    /// How fast it drives, in m/s.
    pub velocity: [f32; 2],
    /// Its game stands still, and the server goes on.
    pub is_stuck: bool,
    /// The records of its last update.
    pub said: (Option<PedState>, Option<VehicleState>),
}

impl Player {
    pub fn handle(&self, entity: EntityId) -> Option<EntityHandle> {
        self.frame.session().remote().handle(entity)
    }

    /// Where the game of this player has a vehicle.
    pub fn car_at(&self, car: EntityId) -> [f32; 3] {
        let handle = self.handle(car).expect("the car is there");
        let car = self.game.world().vehicle(handle).expect("live");
        let Vec3 { x, y, z } = car.position().expect("live");
        [x, y, z]
    }

    pub fn own(&self) -> EntityId {
        self.frame.own_ped().expect("a ped").entity
    }

    /// The seat the game has the ped of this player in.
    pub fn sits_in(&self) -> Option<(EntityHandle, sixm_game_api::Seat)> {
        self.game.in_vehicle().expect("a player")
    }

    /// The seat the game of this player has the ped of another in.
    pub fn sees_in(&self, ped: EntityId) -> Option<(EntityHandle, sixm_game_api::Seat)> {
        let ped = self.handle(ped).expect("visible");
        let ped = self.game.world().ped(ped).expect("live");
        ped.vehicle().expect("live").zip(ped.seat().expect("live"))
    }

    pub fn is_seated(&self, vehicle: EntityId, seat: Seat) -> bool {
        self.frame.seat() == SeatState::Seated { vehicle, seat }
    }

    fn drive(&self, car: EntityId) {
        let [x, y] = self.velocity;
        let own = self.game.in_vehicle().expect("a player");
        let Some(handle) = self.handle(car) else {
            return;
        };
        if own == Some((handle, sixm_game_api::Seat::Driver)) && (x, y) != (0.0, 0.0) {
            let vehicle = self.game.world().vehicle(handle).expect("live");
            let at = vehicle.position().expect("live");
            let to = Vec3 {
                x: at.x + x * TICK_S,
                y: at.y + y * TICK_S,
                z: at.z,
            };
            vehicle.set_position(to).expect("live");
        }
    }

    fn read(&mut self, update: &[u8]) {
        let own = self.own();
        let replica = self.frame.session().replica();
        let mut update = StateUpdateDecoder::new(update).expect("an update");
        self.said = (None, None);
        let kind = |handle| match replica.resolve(handle)? == own {
            true => Some(Baseline::Ped(None)),
            false => Some(Baseline::Vehicle(None)),
        };
        while let Some(record) = update.next(kind).expect("readable") {
            match record {
                Record::Ped(_, ped) => self.said.0 = Some(ped),
                Record::Vehicle(_, vehicle) => self.said.1 = Some(vehicle),
            }
        }
    }
}

fn welcome(session: u32, now: Tick) -> Welcome {
    let config = PlayersConfig::default();
    Welcome {
        session,
        server_tick: now.0,
        tick_hz: 30,
        snapshot_hz: config.snapshot_hz,
        n_ped: config.snapshot.n_ped as u16,
        n_vehicle: config.snapshot.n_vehicle as u16,
        interp_delay_ms: 100,
        datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
        routing_bucket: 0,
    }
}

pub struct Street {
    pub world: World,
    server: Players,
    clock: Arc<VirtualClock>,
    pub now: Tick,
    pub players: Vec<Player>,
    pub car: EntityId,
    pub rejects: Counter,
    /// What the server told the players of seats and vehicles.
    pub heard: Vec<(usize, ControlMessage)>,
}

impl Street {
    /// `count` players around the car. Every way takes `delay` ticks.
    pub fn new(count: usize, delay: u32, seats: [[f32; 3]; 4]) -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let config = PlayersConfig {
            ownership: OwnershipConfig {
                seat_offsets: seats,
                ..OwnershipConfig::default()
            },
            spawn_position: [-1.5, 0.0, 0.0],
            ped_model: 7,
            ..PlayersConfig::default()
        };
        let rejects = counter("rejects");
        let (denied, spawned) = (counter("denied"), counter("spawned"));
        let creator = Creator::new(
            CreateConfig::default(),
            ModelList::default(),
            denied,
            spawned,
        );
        let mut world = World::new();
        let car = world
            .spawn(EntityKind::Vehicle, 2, [0.0; 3], 0.0, 0)
            .expect("room");
        let mut street = Self {
            world,
            server: Players::new(config, creator, rejects),
            clock: Arc::new(VirtualClock::new(0, 0)),
            now: Tick(0),
            players: Vec::new(),
            car,
            rejects,
            heard: Vec::new(),
        };
        for index in 0..count {
            street.join(index as u32 + 1, delay, seats);
        }
        // Everyone sees everyone.
        street.ticks(30 + 4 * delay);
        street
    }

    fn join(&mut self, session: u32, delay: u32, seats: [[f32; 3]; 4]) {
        let name = format!("player {session}");
        let id = SessionId(session);
        let id = self
            .server
            .join(&mut self.world, id, None, &name, self.now)
            .expect("room");
        let welcome = welcome(session, self.now);
        let clock = || Arc::clone(&self.clock) as Arc<dyn Clock>;
        let start = Vec3 {
            x: -1.5,
            y: 0.0,
            z: 0.0,
        };
        let mut frame = ClientFrame::new(&welcome, clock(), clock());
        frame.set_seat_offsets(seats);
        self.players.push(Player {
            id,
            game: FakeGame::new(clock(), ModelKey(7), start),
            frame,
            ways: Ways {
                delay,
                ..Ways::default()
            },
            stats: FrameStats::default(),
            velocity: [0.0; 2],
            is_stuck: false,
            said: (None, None),
        });
    }

    /// Writes down what player `index` does from now on.
    pub fn log(
        &mut self,
        index: usize,
        owner: Option<&Path>,
        observer: Option<&Path>,
        label: &str,
    ) {
        let info = LogInfo {
            welcome: &welcome(1, self.now),
            game_build: None,
            label,
            start_unix_ms: 0,
        };
        let logs = PositionLogs::create(owner, observer, &info).expect("files");
        self.players[index].frame.log_into(logs);
    }

    pub fn ticks(&mut self, count: u32) {
        for _ in 0..count {
            self.tick();
        }
    }

    /// One tick of the server, and one frame of everyone.
    pub fn tick(&mut self) {
        self.clock.advance(TICK_US);
        self.now += 1;
        let now = self.now.0;
        for player in &mut self.players {
            while let Some(parcel) = player.ways.outbound.next(now) {
                let (server, world, tick) = (&mut self.server, &mut self.world, self.now);
                let is_fine = match parcel {
                    Parcel::Message(message) => {
                        server.receive_control(world, player.id, &message, tick)
                    }
                    Parcel::Datagram(datagram) => {
                        server.receive_datagram(world, player.id, &datagram, tick)
                    }
                };
                assert!(is_fine, "disconnected");
            }
        }
        self.server.tick(&mut self.world, self.now);
        for notice in self.server.notices() {
            let of = |player: &Player| player.id == notice.client;
            let index = self.players.iter().position(of).expect("here");
            let ways = &mut self.players[index].ways;
            let arrives = now + ways.delay + ways.stream_delay;
            match notice.message {
                ControlMessage::SeatGranted { .. }
                | ControlMessage::SeatDenied { .. }
                | ControlMessage::OwnershipRevoked { .. } => {
                    self.heard.push((index, notice.message.clone()));
                }
                _ => {}
            }
            ways.inbound.send(arrives, Parcel::Message(notice.message));
        }
        let players = &mut self.players;
        self.server.send(&self.world, self.now, |client, datagram| {
            let mut players = players.iter_mut();
            let player = players.find(|player| player.id == client).expect("here");
            let parcel = Parcel::Datagram(datagram.to_vec());
            player.ways.inbound.send(now + player.ways.delay, parcel);
        });
        for player in &mut self.players {
            if player.is_stuck {
                continue;
            }
            player.ways.now = now;
            player.ways.now_us = self.clock.monotonic_us().0;
            player.game.advance();
            player.drive(self.car);
            let game: &dyn Game = &player.game;
            let ways = &mut player.ways;
            player.stats = player.frame.advance(Some(game), &Held::default(), ways);
            if let Some((_, Parcel::Datagram(update))) = player.ways.outbound.0.back() {
                let update = update.clone();
                player.read(&update);
            }
        }
    }

    /// What the server tells player `index` takes `ticks` longer from now on.
    pub fn hold_answers(&mut self, index: usize, ticks: u32) {
        self.players[index].ways.stream_delay = ticks;
    }

    /// Player `index` asks for a seat of the car, and gets it.
    pub fn enter(&mut self, index: usize, seat: Seat) {
        self.players[index].frame.enter(self.car, seat);
        for _ in 0..30 {
            self.tick();
            if self.players[index].is_seated(self.car, seat) {
                return;
            }
        }
        panic!("{:?}", self.players[index].frame.seat_refusal());
    }

    /// Where the server has an entity.
    pub fn at(&self, entity: EntityId) -> [f32; 3] {
        self.world.position(entity).expect("live")
    }

    /// Another vehicle, which everyone is told of when it is near enough.
    pub fn park(&mut self, position: [f32; 3], bucket: u16) -> EntityId {
        self.world
            .spawn(EntityKind::Vehicle, 2, position, 0.0, bucket)
            .expect("room")
    }

    /// Where player `index` is shown entity.
    pub fn shown(&self, index: usize, entity: EntityId) -> EntityState {
        let mut shown = self.players[index].frame.session().remote().shown();
        let (_, shown) = shown.find(|(other, _)| *other == entity).expect("shown");
        shown.state
    }
}

pub fn metres(a: [f32; 3], b: [f32; 3]) -> f32 {
    let square: f32 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    square.sqrt()
}
