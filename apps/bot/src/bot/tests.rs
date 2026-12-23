//! Bots and the players of a server, with a link in between and a clock the test moves.

use std::collections::VecDeque;
use std::path::PathBuf;

use sixm_client_core::{LogInfo, PositionLogs};
use sixm_common::{ClientId, SessionId};
use sixm_proto::MAX_DATAGRAM_PAYLOAD;
use sixm_sync::{CreateConfig, Creator, ModelList, Players, PlayersConfig};
use sixm_telemetry::VirtualClock;
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::position_log::{
    PositionLogStats, SampleRole, Thresholds, compare, read_position_log,
};
use sixm_world::{EntityKind, WorldTick};

use super::*;
use crate::scenario::Scenario;

const TICK_US: i64 = 33_333;
/// Ticks one way, unless a test needs more.
const LATENCY: usize = 2;

struct Server {
    world: WorldTick,
    players: Players,
    now: Tick,
    clock: Arc<VirtualClock>,
    rejects: Counter,
}

enum ToBot {
    Message(ControlMessage),
    Datagram(Vec<u8>),
}

struct Link {
    client: ClientId,
    welcome: Welcome,
    bot: Bot,
    /// What is on its way, one entry per tick.
    down: VecDeque<Vec<ToBot>>,
    up: VecDeque<(Option<Vec<u8>>, Vec<ControlMessage>)>,
    /// Whether what the bot sends gets lost.
    is_mute: bool,
}

impl Server {
    fn new() -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let rejects = counter("rejects");
        let mut world = WorldTick::default();
        world.advance(Tick(1_000), []);
        let creator = Creator::new(
            CreateConfig::default(),
            ModelList::default(),
            counter("denied"),
            counter("spawned"),
        );
        Self {
            world,
            players: Players::new(PlayersConfig::default(), creator, rejects),
            now: Tick(1_000),
            clock: Arc::new(VirtualClock::new(9_000_000, 0)),
            rejects,
        }
    }

    fn join(&mut self, session: u32, scenario: Scenario) -> Link {
        self.join_from_afar(session, scenario, LATENCY)
    }

    /// The first session is that of the first bot of the scenario, and so on.
    fn join_from_afar(&mut self, session: u32, scenario: Scenario, latency: usize) -> Link {
        let script = Script::new(scenario, session as u16 - 1, session);
        let (world, name) = (self.world.world_mut(), format!("bot-{session}"));
        let client = self
            .players
            .join(world, SessionId(session), None, &name, self.now)
            .expect("room");
        let welcome = Welcome {
            session,
            server_tick: self.now.0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        let logs = PositionLogs::default();
        let dropped = Registry::new().counter("dropped").expect("new registry");
        Link {
            client,
            welcome: welcome.clone(),
            bot: Bot::new(&welcome, script, logs, self.clock.clone(), dropped),
            down: (0..latency).map(|_| Vec::new()).collect(),
            up: (0..latency).map(|_| (None, Vec::new())).collect(),
            is_mute: false,
        }
    }

    fn tick(&mut self, links: &mut [Link]) {
        self.clock.advance(TICK_US);
        self.now += 1;
        let now = self.now;
        self.world.advance(now, []);
        for link in links.iter_mut() {
            for sent in link.down.pop_front().expect("one per tick") {
                match sent {
                    ToBot::Message(message) => link.bot.hear(message),
                    ToBot::Datagram(datagram) => link.bot.receive(&datagram),
                }
            }
            link.down.push_back(Vec::new());
            let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
            let update = link.bot.tick(&mut buffer).filter(|_| !link.is_mute);
            let update = update.map(<[u8]>::to_vec);
            let messages = std::mem::take(&mut link.bot.outbox);
            link.up.push_back((update, messages));
            let (update, messages) = link.up.pop_front().expect("one per tick");
            let (world, players) = (self.world.world_mut(), &mut self.players);
            for message in messages {
                assert!(players.receive_control(world, link.client, &message, now));
            }
            if let Some(update) = update {
                assert!(players.receive_datagram(world, link.client, &update, now));
            }
        }
        self.players.tick(self.world.world_mut(), now);
        for notice in self.players.notices() {
            let link = links.iter_mut().find(|link| link.client == notice.client);
            let link = link.expect("a client that is there");
            let newest = link.down.back_mut().expect("one per tick");
            newest.push(ToBot::Message(notice.message));
        }
        self.players.send(self.world.world(), now, |client, bytes| {
            let link = links.iter_mut().find(|link| link.client == client);
            let newest = link.expect("a client").down.back_mut();
            let datagram = ToBot::Datagram(bytes.to_vec());
            newest.expect("one per tick").push(datagram);
        });
    }

    /// Where the server has the ped of a bot.
    fn position(&self, link: &Link) -> [f32; 3] {
        let entity = link.bot.frame.own_ped().expect("a ped").entity;
        self.world.world().position(entity).expect("live")
    }
}

/// A file of its own, removed at the end.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let file = format!("sixm-bot-{}-{name}.plog", std::process::id());
        Self(std::env::temp_dir().join(file))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Link {
    /// Logs where the ped of the bot is and where it sees the others, into `owner` and `observer`.
    fn log_into(&mut self, owner: &TempFile, observer: &TempFile) {
        let info = LogInfo {
            welcome: &self.welcome,
            game_build: None,
            label: "bot",
            start_unix_ms: 0,
        };
        let logs = PositionLogs::create(Some(&owner.0), Some(&observer.0), &info);
        self.bot.frame.log_into(logs.expect("files"));
    }

    /// Waits until nothing more is written, for when it is not known how much there is to write.
    fn let_logs_rest(&self) {
        let logs = self.bot.frame.logs();
        let written = || {
            let owner = logs.owner.as_ref().map(|log| log.stats().written);
            (owner, logs.observer.as_ref().map(|log| log.stats().written))
        };
        let mut before = None;
        while before != Some(written()) {
            before = Some(written());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until the logs are nearly on the disk. Their rings are made for the pace of a session,
    /// and a test is faster.
    fn let_catch_up(&self, ticks: u64) {
        let logs = self.bot.frame.logs();
        let is_behind = |stats: PositionLogStats| stats.written + 500 < ticks;
        while logs
            .owner
            .as_ref()
            .is_some_and(|log| is_behind(log.stats()))
            || (logs.observer.as_ref()).is_some_and(|log| is_behind(log.stats()))
        {
            std::thread::yield_now();
        }
    }
}

#[test]
fn a_minute_of_walking_is_legitimate_and_is_logged() {
    let files = ["owner-1", "observer-1", "owner-2", "observer-2"].map(TempFile::new);
    let mut server = Server::new();
    let mut links = [
        server.join(1, Scenario::Walk),
        server.join(2, Scenario::Idle),
    ];
    links[0].log_into(&files[0], &files[1]);
    links[1].log_into(&files[2], &files[3]);
    let mut seen_after = None;
    let mut farthest = 0.0_f32;
    for tick in 0..1_800_u64 {
        server.tick(&mut links);
        for link in &links {
            // Before the ped is there, and while it is too early to be shown, nothing is written.
            link.let_catch_up(tick.saturating_sub(100));
        }
        if seen_after.is_none() && links[1].bot.counts.remote > 0 {
            seen_after = Some(tick);
        }
        if tick > 10 {
            let [x, y, _] = server.position(&links[0]);
            farthest = farthest.max(x.hypot(y));
        }
    }
    assert!(
        seen_after.is_some_and(|ticks| ticks <= 60),
        "{seen_after:?}"
    );
    assert_eq!(server.rejects.get(), 0);
    // Around the block of 7 m, whose far corner is at 9.9 m.
    assert!((9.5..10.5).contains(&farthest), "{farthest} m");

    for link in links {
        let (counts, finished) = link.bot.finish();
        finished.expect("written");
        assert_eq!((counts.players_joined, counts.most_remote), (1, 1));
        assert_eq!((counts.take_backs, counts.unreadable), (0, 0));
        // Two samples and a bit more per tick, and nothing that costs more than its 48 bytes.
        let log = counts.log.expect("logs");
        assert_eq!((log.dropped, log.write_errors), (0, 0));
        assert!((3_400..3_700).contains(&log.written), "{log:?}");
    }
    let [owner, _, _, observer] = &files;
    let owner = read_position_log(&owner.0).expect("readable");
    assert_eq!(owner.header().role, SampleRole::Owner);
    let ticks: Vec<_> = owner.samples().map(|sample| sample.tick).collect();
    assert!(ticks.len() > 1_780, "{}", ticks.len());
    assert!(
        ticks.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "no hole"
    );
    assert_eq!(owner.events().count(), 1, "its spawn");

    // What the other one shows is late, but on each tick it is where the ped was.
    let observer = read_position_log(&observer.0).expect("readable");
    assert_eq!(observer.header().role, SampleRole::Observer);
    let result = compare(&owner, &[observer], Thresholds::default()).expect("comparable");
    assert!(result.matched > 1_700, "{result}");
    let worst = result.per_entity.iter().map(|error| error.max);
    let worst = worst.fold(0.0, f64::max);
    assert!(worst < 0.1, "{worst} m: {result}");
}

#[test]
fn a_bot_that_was_silent_goes_on_from_where_the_server_froze_it() {
    let mut server = Server::new();
    let mut links = [server.join(1, Scenario::Walk)];
    let ticks = |server: &mut Server, links: &mut [Link], count, is_mute| {
        links[0].is_mute = is_mute;
        for _ in 0..count {
            server.tick(links);
        }
    };
    ticks(&mut server, &mut links, 60, false);
    ticks(&mut server, &mut links, 60, true);
    assert_eq!(links[0].bot.counts.take_backs, 1);
    let frozen = server.position(&links[0]);
    ticks(&mut server, &mut links, 5, true);
    assert_eq!(server.position(&links[0]), frozen);

    ticks(&mut server, &mut links, 90, false);
    assert!(links[0].bot.frame.own_ped().is_some_and(|ped| ped.is_own));
    assert_eq!(links[0].bot.counts.take_backs, 1);
    assert_eq!(links[0].bot.counts.most_remote, 0, "its own ped");
    let [x, y, _] = server.position(&links[0]);
    let walked = (x - frozen[0]).hypot(y - frozen[1]);
    assert!((1.0..4.2).contains(&walked), "{walked} m in 3 s");
    assert_eq!(server.rejects.get(), 0);
}

/// The server takes a silent ped back after half a second, less than this bot needs to hear of it.
#[test]
fn a_bot_on_a_slow_connection_gets_its_ped_in_the_end() {
    let mut server = Server::new();
    let mut links = [server.join_from_afar(1, Scenario::Walk, 10)];
    for _ in 0..200 {
        server.tick(&mut links);
    }
    let bot = &links[0].bot;
    assert_eq!(bot.counts.take_backs, 1);
    assert!(bot.frame.own_ped().is_some_and(|ped| ped.is_own));
    let [x, y, _] = server.position(&links[0]);
    assert!(x.hypot(y) > 2.0, "it walks");
    assert_eq!(server.rejects.get(), 0);
}

#[test]
fn two_bots_share_a_car_and_leave_nothing_in_it() {
    let files = ["ride-1", "seen-1", "ride-2", "seen-2"].map(TempFile::new);
    let mut server = Server::new();
    let world = server.world.world_mut();
    let car = world.spawn(EntityKind::Vehicle, 2, [8.0, 0.0, 0.0], 0.0, 0);
    let car = car.expect("room");
    let mut links = vec![
        server.join(1, Scenario::VehicleRoundtrip),
        server.join(2, Scenario::VehicleRoundtrip),
        server.join(3, Scenario::Idle),
    ];
    links[0].log_into(&files[0], &files[1]);
    links[1].log_into(&files[2], &files[3]);
    let (mut together, mut farthest) = (0, 0.0_f32);
    for tick in 0..2_400_u64 {
        server.tick(&mut links);
        if tick % 100 == 0 {
            links.iter().for_each(Link::let_logs_rest);
        }
        links[2].bot.look_for_cars();
        if let Some(seen) = links[2].bot.cars.first() {
            together += u32::from(seen.is_driven && seen.has_passenger);
        }
        let [x, y, _] = server.world.world().position(car).expect("live");
        farthest = farthest.max((x - 8.0).hypot(y));
    }
    assert_eq!(server.rejects.get(), 0);
    assert!(farthest > 10.0, "{farthest} m");
    assert!(together > 300, "{together} ticks");

    // They leave wherever they are, and the car stays.
    for link in links.drain(..2) {
        let world = server.world.world_mut();
        let now = server.now;
        server
            .players
            .leave(world, link.client, sixm_proto::LeaveReason::Quit, now);
        let (counts, finished) = link.bot.finish();
        finished.expect("written");
        assert!(counts.rides >= 2, "{counts:?}");
        assert_eq!((counts.seat_denials, counts.take_backs), (0, 0));
    }
    for _ in 0..30 {
        server.tick(&mut links);
    }
    let bot = &mut links[0].bot;
    bot.look_for_cars();
    let [seen] = bot.cars[..] else {
        panic!("one car: {:?}", bot.cars);
    };
    assert!(!seen.is_driven && !seen.has_passenger, "{seen:?}");
    assert_eq!(bot.frame.session().replica().remote().count(), 1);

    let [ride_1, seen_1, ride_2, seen_2] = files;
    for (owner, observer) in [(ride_1, seen_2), (ride_2, seen_1)] {
        let logs = [owner, observer].map(|file| read_position_log(&file.0).expect("readable"));
        let [owner, observer] = logs;
        let result = compare(&owner, &[observer], Thresholds::default()).expect("comparable");
        assert!(result.matched > 1_000, "{result}");
        assert_eq!(result.violations, [], "{result}");
    }
}

/// They start in one place, go apart, and meet there again.
#[test]
fn players_that_cross_come_into_view_once() {
    let mut server = Server::new();
    let mut links = [1, 5].map(|session| server.join(session, Scenario::Walk));
    let mut near = 0;
    for _ in 0..1_300 {
        server.tick(&mut links);
        if links.iter().all(|link| link.bot.frame.own_ped().is_some()) {
            let [a, b] = [0, 1].map(|bot| server.position(&links[bot]));
            near += u32::from((a[0] - b[0]).hypot(a[1] - b[1]) < 1.5);
        }
    }
    assert!(near > 60, "{near} ticks near each other");
    for link in &links {
        let counts = &link.bot.counts;
        // The own ped, and the other. Each before what is said of it.
        assert_eq!((counts.entered, counts.exited), (2, 0));
        assert_eq!(counts.unreadable, 0);
    }
}
