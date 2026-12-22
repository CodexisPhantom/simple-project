//! Bots and the players of a server, with a link in between and a clock the test moves.

use std::collections::VecDeque;
use std::path::PathBuf;

use sixm_common::{ClientId, SessionId};
use sixm_proto::MAX_DATAGRAM_PAYLOAD;
use sixm_sync::{CreateConfig, Creator, ModelList, Players, PlayersConfig};
use sixm_telemetry::VirtualClock;
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::position_log::{
    PositionLogHeader, PositionLogWriter, Record, SampleRole, Thresholds, compare,
    read_position_log,
};
use sixm_world::WorldTick;

use super::*;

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
    bot: Bot,
    /// What is on its way, one entry per tick.
    down: VecDeque<Vec<ToBot>>,
    up: VecDeque<Option<Vec<u8>>>,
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

    fn join(&mut self, session: u32, scenario: Scenario, log: Option<&PathBuf>) -> Link {
        self.join_from_afar(session, scenario, log, LATENCY)
    }

    fn join_from_afar(
        &mut self,
        session: u32,
        scenario: Scenario,
        log: Option<&PathBuf>,
        latency: usize,
    ) -> Link {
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
        let log = log.map(|path| PositionLog::create(path, &name, &welcome, 0).expect("a file"));
        Link {
            client,
            bot: Bot::new(&welcome, scenario, log, self.clock.clone()),
            down: (0..latency).map(|_| Vec::new()).collect(),
            up: (0..latency).map(|_| None).collect(),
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
            link.up.push_back(update.map(<[u8]>::to_vec));
            if let Some(update) = link.up.pop_front().expect("one per tick") {
                let world = self.world.world_mut();
                let players = &mut self.players;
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
        let entity = link.bot.avatar.as_ref().expect("a ped").entity;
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

/// Waits until few of the `sent` samples are left to write. The ring of the writer is made for the
/// pace of a session, and a test is faster.
fn let_catch_up(writer: &PositionLogWriter, sent: u64) {
    while writer.stats().written + 500 < sent {
        std::thread::yield_now();
    }
}

#[test]
fn a_minute_of_walking_is_legitimate_and_is_logged() {
    let file = TempFile::new("walk");
    let mut server = Server::new();
    let mut links = [
        server.join(1, Scenario::Walk, Some(&file.0)),
        server.join(2, Scenario::Idle, None),
    ];
    let mut seen_after = None;
    let mut farthest = 0.0_f32;
    for tick in 0..1_800 {
        server.tick(&mut links);
        let log = links[0].bot.log.as_ref().expect("a log");
        let_catch_up(log.writer(), tick);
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

    let [walker, idler] = links;
    let (counts, _) = idler.bot.finish();
    assert_eq!((counts.players_joined, counts.most_remote), (1, 1));
    assert_eq!((counts.take_backs, counts.unreadable), (0, 0));
    let (counts, finished) = walker.bot.finish();
    finished.expect("written");
    assert_eq!((counts.take_backs, counts.unreadable), (0, 0));

    let owner = read_position_log(&file.0).expect("readable");
    assert_eq!(owner.header().role, SampleRole::Owner);
    let ticks: Vec<_> = owner.samples().map(|sample| sample.tick).collect();
    assert!(ticks.len() > 1_780, "{}", ticks.len());
    assert!(
        ticks.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "no hole"
    );
    assert_eq!(owner.events().count(), 1, "its spawn");

    // An observer that saw exactly that: every sample outside the grace after the spawn matches.
    let copy = TempFile::new("walk-observer");
    let header = PositionLogHeader {
        role: SampleRole::Observer,
        peer: sixm_telemetry::position_log::PeerId(2),
        ..owner.header().clone()
    };
    let writer = PositionLogWriter::create(&copy.0, header).expect("a file");
    for record in owner.records() {
        if let Record::Sample(sample) = record {
            let_catch_up(&writer, u64::from(sample.tick - ticks[0]));
            writer.sample(sample);
        }
    }
    writer.finish().expect("written");
    let observer = read_position_log(&copy.0).expect("readable");
    let result = compare(&owner, &[observer], Thresholds::default()).expect("comparable");
    assert!(result.matched > 1_700, "{}", result.matched);
}

#[test]
fn a_bot_that_was_silent_goes_on_from_where_the_server_froze_it() {
    let mut server = Server::new();
    let mut links = [server.join(1, Scenario::Walk, None)];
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
    assert!(links[0].bot.avatar.as_ref().is_some_and(|it| it.is_own));
    assert_eq!(links[0].bot.counts.take_backs, 1);
    let [x, y, _] = server.position(&links[0]);
    let walked = (x - frozen[0]).hypot(y - frozen[1]);
    assert!((1.0..4.2).contains(&walked), "{walked} m in 3 s");
    assert_eq!(server.rejects.get(), 0);
}

/// The server takes a silent ped back after half a second, less than this bot needs to hear of it.
#[test]
fn a_bot_on_a_slow_connection_gets_its_ped_in_the_end() {
    let mut server = Server::new();
    let mut links = [server.join_from_afar(1, Scenario::Walk, None, 10)];
    for _ in 0..200 {
        server.tick(&mut links);
    }
    let bot = &links[0].bot;
    assert_eq!(bot.counts.take_backs, 1);
    assert!(bot.avatar.as_ref().is_some_and(|avatar| avatar.is_own));
    let [x, y, _] = server.position(&links[0]);
    assert!(x.hypot(y) > 2.0, "it walks");
    assert_eq!(server.rejects.get(), 0);
}
