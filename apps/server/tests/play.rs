//! Players with their games on the real server, through `visit` and the frames of the game.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::Server;
use sixm_client_core::visit::visit_blocking;
use sixm_client_core::{News, Play, play};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, ModelKey, Vec3};
use sixm_net::identity::{PinStore, ServerAddress};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, SystemClock};

/// Longer than anything takes that a test waits for: a server that was killed is missed only after
/// the idle timeout of the connection, 30 s.
const PATIENCE: Duration = Duration::from_secs(45);
const FRAME: Duration = Duration::from_millis(16);

/// A player with a game that is not there, joined as the client DLL joins.
struct Player {
    game: FakeGame,
    play: Play,
    news: Receiver<News>,
}

impl Player {
    fn join(server: &Server, name: &str) -> Self {
        let address = server.address();
        let (host, port) = address.rsplit_once(':').expect("a port");
        let address = ServerAddress::new(host, port.parse().expect("a number")).expect("a server");
        let pins: PathBuf = server.folder.join(format!("{name}.pins"));
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 0,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: Some(name.to_owned()),
            ticket: None,
        };
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        // A server without build data names model 0 for every ped.
        let models = vec![ModelKey(0)];
        let (joins, play) =
            play(Arc::clone(&clock), &Registry::new(), models).expect("new metrics");
        let (tell, news) = channel();
        std::thread::spawn(move || {
            let told = |it: News| {
                // The player confirms the key of the server.
                if let News::Refused(trouble) = &it
                    && let Some(key) = trouble.key
                {
                    let mut store = PinStore::default();
                    store.pin(address.clone(), key, 0).expect("a new pin");
                    std::fs::write(&pins, store.to_string()).expect("the pins");
                }
                let _ = tell.send(it);
            };
            let next = || Some(hello.clone());
            visit_blocking(&address, next, &pins, &joins, told).expect("a runtime");
        });
        let game = FakeGame::new(clock, ModelKey(0), Vec3::default());
        Self { game, play, news }
    }

    fn frame(&mut self) {
        self.game.advance();
        self.play.frame(&self.game);
    }

    /// Where the own ped is.
    fn at(&self) -> Vec3 {
        let player = self.game.player().expect("a player");
        player.state().expect("on foot").position
    }

    fn walk(&self, by: f32) {
        let ped = self.game.player().expect("a player").ped().expect("a ped");
        let ped = self.game.world().ped(ped).expect("live");
        let at = self.at();
        let to = Vec3 { x: at.x + by, ..at };
        ped.set_position(to).expect("live");
    }

    /// Where this game has the peds of the others.
    fn others(&self) -> Vec<Vec3> {
        let Some(session) = self.play.session() else {
            return Vec::new();
        };
        let peds = session.session().remote().there();
        peds.filter_map(|(_, handle)| {
            let ped = self.game.world().ped(handle).ok()?;
            ped.position().ok()
        })
        .collect()
    }

    fn is_over(&self) -> bool {
        self.news.try_iter().any(|it| matches!(it, News::Ended(_)))
    }
}

/// Runs the frames of the players until `is_done`.
fn until(players: &mut [&mut Player], what: &str, mut is_done: impl FnMut(&[&mut Player]) -> bool) {
    let end = Instant::now() + PATIENCE;
    while !is_done(players) {
        assert!(Instant::now() < end, "{what} takes too long");
        players.iter_mut().for_each(|it| it.frame());
        sleep(FRAME);
    }
}

/// Whether `seer` has the one other where that one is.
fn sees(seer: &Player, seen: &Player) -> bool {
    let [there] = seer.others()[..] else {
        return false;
    };
    let at = seen.at();
    (there.x - at.x).hypot(there.y - at.y) < 0.5
}

/// `walker` walks 3 m, and both go on until `seer` has it there.
fn walks(walker: &mut Player, seer: &mut Player) {
    let goal = walker.at().x + 3.0;
    until(&mut [walker, seer], "the walk", |it| {
        if it[0].at().x < goal {
            it[0].walk(0.03);
            return false;
        }
        sees(it[1], it[0])
    });
}

#[test]
fn players_see_each_other_move_and_leave() {
    let server = Server::start("play");
    let mut ann = Player::join(&server, "ann");
    let mut bob = Player::join(&server, "bob");
    until(&mut [&mut ann, &mut bob], "the join", |it| {
        sees(it[0], it[1]) && sees(it[1], it[0])
    });
    walks(&mut ann, &mut bob);
    walks(&mut bob, &mut ann);

    // The game of bob stands still, the network and the others do not.
    let stalled = Instant::now();
    let goal = ann.at().x + 3.0;
    while stalled.elapsed() < Duration::from_secs(2) {
        if ann.at().x < goal {
            ann.walk(0.03);
        }
        ann.frame();
        sleep(FRAME);
    }
    assert!(!ann.is_over() && !bob.is_over());
    until(&mut [&mut ann, &mut bob], "after the stall", |it| {
        sees(it[1], it[0]) && sees(it[0], it[1])
    });

    // Ann's game ends, and with it the session: the ped goes.
    drop(ann);
    until(&mut [&mut bob], "the leave", |it| {
        it[0].game.entity_count() == 1
    });

    // The server goes away: nothing of its session stays in the game.
    let mut cat = Player::join(&server, "cat");
    until(&mut [&mut bob, &mut cat], "the third", |it| {
        it.iter().all(|it| it.game.entity_count() == 2)
    });
    drop(server);
    until(&mut [&mut bob, &mut cat], "the end", |it| {
        it.iter()
            .all(|it| it.play.session().is_none() && it.game.entity_count() == 1)
    });
    assert!(bob.is_over() && cat.is_over());
}
