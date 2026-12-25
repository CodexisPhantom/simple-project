//! What a client counts, on a real server with a crowd that never stands still.

use std::sync::Arc;

use sixm_client_core::{ClientFrame, ClientMetrics, Held, Link};
use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, ModelKey, Vec3};
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_sync::{CreateConfig, Creator, ModelList, Players, PlayersConfig};
use sixm_telemetry::metrics::{HistogramSnapshot, Registry, Sample, export, names};
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};
use sixm_world::{EntityKind, MovementState, StateClaim, World};

const TICK_US: i64 = 33_333;
/// What a server has by default.
const N_PED: usize = 64;

/// What is on its way for a tick.
#[derive(Default)]
struct Ways {
    now_us: i64,
    down: Vec<Result<ControlMessage, Vec<u8>>>,
    up: Vec<Vec<u8>>,
}

impl Link for Ways {
    fn deliver(&mut self, frame: &mut ClientFrame) {
        let at = MonotonicUs(self.now_us);
        for parcel in self.down.drain(..) {
            match parcel {
                Ok(message) => frame.on_control(&message, at),
                Err(datagram) => frame.on_datagram(&datagram, at),
            }
        }
    }

    fn send_update(&mut self, _: MonotonicUs, update: &[u8]) {
        self.up.push(update.to_vec());
    }

    fn send_message(&mut self, message: ControlMessage) {
        panic!("nothing to say: {message:?}");
    }
}

/// One player among entities that change everything they can in every tick.
struct Crowd {
    world: World,
    server: Players,
    clock: Arc<VirtualClock>,
    now: Tick,
    client: ClientId,
    game: FakeGame,
    frame: ClientFrame,
    ways: Ways,
    others: Vec<EntityId>,
    registry: Registry,
    /// What the link carried since the metrics are there.
    carried: [u64; 2],
}

impl Crowd {
    /// The client sees `n_ped` peds at most, its own among them.
    fn new(peds: usize, vehicles: usize, n_ped: usize) -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("a new name");
        let mut config = PlayersConfig::default();
        config.snapshot.n_ped = n_ped;
        // The sizes of networking.md §10 are those of a snapshot that has everybody in it.
        config.interest.far_every = 1;
        let (denied, spawned) = (counter("denied"), counter("spawned"));
        let creator = Creator::new(
            CreateConfig::default(),
            ModelList::default(),
            denied,
            spawned,
        );
        let mut world = World::new();
        let kinds = std::iter::repeat_n(EntityKind::Ped, peds)
            .chain(std::iter::repeat_n(EntityKind::Vehicle, vehicles));
        let spawn = |(index, kind)| {
            let position = [index as f32 * 0.5, 5.0, 0.0];
            world.spawn(kind, 1, position, 0.0, 0).expect("room")
        };
        let others = kinds.enumerate().map(spawn).collect();
        let welcome = Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: config.snapshot_hz,
            n_ped: config.snapshot.n_ped as u16,
            n_vehicle: config.snapshot.n_vehicle as u16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        let mut server = Players::new(config, creator, counter("rejects"));
        let client = server.join(&mut world, SessionId(1), None, "ann", Tick(0));
        let clock = Arc::new(VirtualClock::new(0, 0));
        let shared = || Arc::clone(&clock) as Arc<dyn Clock>;
        let mut crowd = Self {
            world,
            server,
            now: Tick(0),
            client: client.expect("room"),
            game: FakeGame::new(shared(), ModelKey(0), Vec3::default()),
            frame: ClientFrame::new(&welcome, shared(), shared()),
            clock,
            ways: Ways::default(),
            others,
            registry: Registry::new(),
            carried: [0; 2],
        };
        // Until everyone is there, and nothing is new.
        crowd.ticks(150);
        let metrics = ClientMetrics::register(&crowd.registry).expect("a new registry");
        crowd.frame.count_into(metrics);
        crowd.carried = [0; 2];
        crowd
    }

    /// Everything differs from what it was in the four ticks before.
    fn move_all(&mut self) {
        let phase = self.now.0 % 5;
        let step = phase as f32;
        for (index, &entity) in self.others.iter().enumerate() {
            let is_ped = self.world.kind(entity) == Some(EntityKind::Ped);
            let movement = [
                MovementState::Idle,
                MovementState::Walk,
                MovementState::Run,
                MovementState::Sprint,
                MovementState::Swim,
            ];
            let claim = StateClaim {
                position: Some([index as f32 * 0.5, 5.0 + step, 0.0]),
                rotation: Some([step * 0.1, 0.0, 0.0]),
                velocity: Some([step, 1.0, 0.0]),
                speed: Some(step * 0.5),
                movement: Some(movement[phase as usize]),
                health: None,
                flags: (!is_ped).then_some(phase as u8),
            };
            self.world.apply(entity, &claim, self.now).expect("live");
        }
    }

    fn ticks(&mut self, count: u32) {
        for _ in 0..count {
            self.clock.advance(TICK_US);
            self.now += 1;
            for update in std::mem::take(&mut self.ways.up) {
                self.carried[1] += update.len() as u64;
                let (server, world) = (&mut self.server, &mut self.world);
                assert!(server.receive_datagram(world, self.client, &update, self.now));
            }
            self.move_all();
            self.server.tick(&mut self.world, self.now);
            let messages = self.server.notices().map(|notice| Ok(notice.message));
            self.ways.down.extend(messages);
            self.server.send(&self.world, self.now, |_, datagram| {
                self.carried[0] += datagram.len() as u64;
                self.ways.down.push(Err(datagram.to_vec()));
            });
            self.ways.now_us = self.clock.monotonic_us().0;
            self.game.advance();
            let game: &dyn Game = &self.game;
            let held = Held::default();
            self.frame.advance(Some(game), &held, &mut self.ways);
        }
    }

    fn sample(&self, name: &str) -> Sample {
        let mut samples = Vec::new();
        self.registry.snapshot(&mut samples);
        let sample = samples.into_iter().find(|sample| sample.name() == name);
        sample.expect("registered")
    }

    fn gauge(&self, name: &str) -> i64 {
        match self.sample(name) {
            Sample::Gauge { value, .. } => value,
            other => panic!("not a gauge: {other:?}"),
        }
    }

    fn snapshot_bytes(&self) -> HistogramSnapshot {
        match self.sample(names::CLIENT_SNAPSHOT_BYTES) {
            Sample::Histogram { histogram, .. } => histogram,
            other => panic!("not a histogram: {other:?}"),
        }
    }
}

#[test]
fn entities_bounded() {
    let mut crowd = Crowd::new(150, 40, N_PED);
    for _ in 0..90 {
        crowd.ticks(1);
        let remote = crowd.gauge(names::CLIENT_ENTITIES_REMOTE);
        assert_eq!(remote, 79, "64 peds with the own one, and 16 vehicles");
        assert_eq!(crowd.gauge(names::CLIENT_ENTITIES_DRAWN), 79);
    }

    let mut few = Crowd::new(7, 3, N_PED);
    few.ticks(1);
    assert_eq!(few.gauge(names::CLIENT_ENTITIES_REMOTE), 10);
}

/// The numbers of networking.md §10.2. Those are bits: whole bytes are sent, and the second
/// datagram of a large snapshot is padded too. The 80 entities of the large one are one more than a
/// client gets, whose own ped takes a place.
#[test]
fn snapshot_bytes_histogram() {
    for (peds, vehicles, bytes) in [(7, 3, 134..=134), (64, 16, 940..=941)] {
        let mut crowd = Crowd::new(peds, vehicles, N_PED + 1);
        crowd.ticks(90);
        let sizes = crowd.snapshot_bytes();
        // 20 a second. One is still open, and one began before.
        assert!((58..=60).contains(&sizes.count()), "{}", sizes.count());
        assert!(bytes.contains(&sizes.max()), "{}", sizes.max());
        let mean = sizes.sum() / sizes.count();
        assert!(bytes.contains(&mean), "{mean}");
    }
}

#[test]
fn the_rates_are_what_the_link_carried() {
    let mut crowd = Crowd::new(7, 3, N_PED);
    crowd.ticks(1);
    crowd.carried = [0; 2];
    crowd.ticks(31);
    let rates = [
        names::CLIENT_NET_RX_BYTES_PER_S,
        names::CLIENT_NET_TX_BYTES_PER_S,
    ];
    let rates = rates.map(|name| crowd.gauge(name) as f64);
    for (rate, carried) in rates.into_iter().zip(crowd.carried) {
        let ratio = rate / carried as f64;
        assert!((0.9..1.1).contains(&ratio), "{rate} for {carried} bytes");
    }
}

/// A name is an API: the D1 analysis reads this line.
#[test]
fn the_names_in_the_metrics_line() {
    let registry = Registry::new();
    ClientMetrics::register(&registry).expect("a new registry");
    let mut samples = Vec::new();
    registry.snapshot(&mut samples);
    let line = export::log_line(&samples);
    let names: Vec<_> = line
        .split(' ')
        .filter_map(|field| Some(field.split_once('=')?.0))
        .collect();
    assert_eq!(
        names,
        [
            "event",
            "sixm_client_net_rx_bytes_per_s",
            "sixm_client_net_tx_bytes_per_s",
            "sixm_client_snapshot_bytes_p50",
            "sixm_client_snapshot_bytes_p95",
            "sixm_client_snapshot_bytes_p99",
            "sixm_client_snapshot_bytes_max",
            "sixm_client_snapshot_bytes_count",
            "sixm_client_entities_remote",
            "sixm_client_entities_drawn",
            "sixm_client_script_cpu_us_p50",
            "sixm_client_script_cpu_us_p95",
            "sixm_client_script_cpu_us_p99",
            "sixm_client_script_cpu_us_max",
            "sixm_client_script_cpu_us_count",
            "sixm_client_write_batch_us_p50",
            "sixm_client_write_batch_us_p95",
            "sixm_client_write_batch_us_p99",
            "sixm_client_write_batch_us_max",
            "sixm_client_write_batch_us_count",
            "sixm_client_write_calls_total",
            "sixm_client_position_log_errors_total",
            "sixm_client_ui_paints_total",
            "sixm_client_ui_paints_dropped_total",
        ]
    );
}
