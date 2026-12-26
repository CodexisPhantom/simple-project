//! Players with their games on the real server, through `visit` and the frames of the game.

mod common;

#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::{Server, write};
#[cfg(unix)]
use sixm_client_core::Joins;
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

/// What `[models]` of the build data names `player_ped`.
const PLAYER_PED: ModelKey = ModelKey(0x6b13_b6b4_3f95_9856);

/// A player with a game that is not there, joined as the client DLL joins.
struct Player {
    game: Arc<FakeGame>,
    play: Play,
    news: Receiver<News>,
}

/// How a client reaches the server.
#[derive(Clone, Copy)]
enum By {
    /// From its own process, as the DLL does.
    Itself,
    /// Through a program that has the network, as the mod of PengVIn does.
    #[cfg(unix)]
    Helper,
}

impl Player {
    fn join(server: &Server, name: &str, by: By) -> Self {
        // What the client logs, and its scripts say, is shown when a test fails.
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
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
        let at = Vec3::default();
        let game = Arc::new(FakeGame::new(Arc::clone(&clock), ModelKey(0), at));
        let root = server.folder.join(name);
        #[cfg(unix)]
        let data = root.clone();
        let in_it = Arc::clone(&game) as _;
        let (joins, play) = play(
            clock,
            &Registry::new(),
            in_it,
            // As the client DLL: only what the build has is made. 1 is for the script below.
            vec![PLAYER_PED, ModelKey(1)],
            root,
        )
        .expect("new metrics");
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
            match by {
                By::Itself => {
                    visit_blocking(&address, next, &pins, &joins, told).expect("a runtime");
                }
                #[cfg(unix)]
                By::Helper => through_helper(&address, next, &pins, &data, &joins, told),
            }
        });
        Self { game, play, news }
    }

    fn frame(&mut self) {
        self.game.advance();
        self.play.frame();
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

/// The visit of a game that has no network: `serve` is the helper program, in a thread of the test.
#[cfg(unix)]
fn through_helper(
    server: &ServerAddress,
    hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    root: &Path,
    joins: &Joins,
    tell: impl FnMut(News),
) {
    let runtime = || {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.enable_all().build().expect("a runtime")
    };
    let (ours, theirs) = UnixStream::pair().expect("a pair");
    let helper = std::thread::spawn(move || {
        runtime().block_on(async {
            theirs.set_nonblocking(true).expect("a socket");
            let theirs = tokio::net::UnixStream::from_std(theirs).expect("a socket");
            sixm_client_core::bridge::serve(theirs)
                .await
                .expect("serves");
        });
    });
    runtime().block_on(async {
        ours.set_nonblocking(true).expect("a socket");
        let ours = tokio::net::UnixStream::from_std(ours).expect("a socket");
        sixm_client_core::bridge::visit(ours, server, hello, pins, root, joins, tell).await;
    });
    helper.join().expect("the helper ends with its game");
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
    see_move_and_leave("play", By::Itself);
}

#[cfg(unix)]
#[test]
fn players_see_each_other_through_a_helper() {
    see_move_and_leave("play-helper", By::Helper);
}

fn see_move_and_leave(name: &str, by: By) {
    let server = Server::start(name);
    let mut ann = Player::join(&server, "ann", by);
    let mut bob = Player::join(&server, "bob", by);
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
    let mut cat = Player::join(&server, "cat", by);
    until(&mut [&mut bob, &mut cat], "the third", |it| {
        it.iter().all(|it| it.game.entity_count() == 2)
    });
    drop(server);
    until(&mut [&mut bob, &mut cat], "the end", |it| {
        it.iter()
            .all(|it| it.play.session().is_none() && it.game.entity_count() == 1)
    });
    assert!(bob.is_over() && cat.is_over());
    // Their own world is back.
    for player in [&bob, &cat] {
        let world = player.game.suppression();
        assert_eq!((world.held, world.restored), (0, 1));
    }
}

/// Says that it is there, and puts a ped beside the player.
const HERE: &str = r#"
client_scripts = ["client.lua"]
capabilities = ["game.read", "game.spawn", "net.trigger"]

[[events]]
name = "here:am"
direction = "client_to_server"
fields = {}
"#;
const HERE_SERVER: &str = r#"RegisterNetEvent("here:am")
AddEventHandler("here:am", function() print("somebody is here") end)"#;
const HERE_CLIENT: &str = r#"TriggerServerEvent("here:am", {})
CreateThread(function()
    CreatePed({ model = 1, at = GetPlayerPosition(), heading = 0 })
end)"#;

#[test]
fn the_scripts_of_the_server_run_in_the_frames_and_leave_nothing_behind() {
    scripts_run_and_leave_nothing("play-scripts", By::Itself);
}

#[cfg(unix)]
#[test]
fn the_scripts_of_the_server_run_through_a_helper() {
    scripts_run_and_leave_nothing("play-scripts-helper", By::Helper);
}

fn scripts_run_and_leave_nothing(name: &str, by: By) {
    let server = Server::with(name, |folder| {
        write(folder, "here", HERE, HERE_SERVER);
        std::fs::write(folder.join("resources/here/client.lua"), HERE_CLIENT).expect("written");
        let cfg =
            "[resources]\nstart = [\"here\"]\n\n[capabilities.here]\ngrant = [\"game.spawn\"]\n";
        std::fs::write(folder.join(common::CONFIG), cfg).expect("server.toml");
    });
    let mut ann = Player::join(&server, "ann", by);
    // The package comes from the server, the script sends an event and spawns.
    until(&mut [&mut ann], "the script", |it| {
        it[0].game.entity_count() == 2
    });
    server.logs("somebody is here");
    drop(server);
    until(&mut [&mut ann], "the end", |it| {
        it[0].play.session().is_none() && it[0].game.entity_count() == 1
    });
}

#[test]
fn a_player_is_held_where_the_server_has_it_until_the_ground_is_there() {
    let settings = "spawn_position = [655.6, 369.7, 5.5]\n";
    let server = Server::with_settings("play-arrive", settings);
    let mut ann = Player::join(&server, "ann", By::Itself);
    ann.game.load_ground(false);
    let there = |it: &Player| (it.at().x - 655.6).hypot(it.at().y - 369.7) < 0.1;
    until(&mut [&mut ann], "the arrival", |it| there(it[0]));
    assert!(ann.game.is_frozen());

    // Held, and the server has it at the same place: another player sees it there.
    let mut bob = Player::join(&server, "bob", By::Itself);
    until(&mut [&mut ann, &mut bob], "the other", |it| {
        sees(it[1], it[0])
    });
    assert!(there(&ann) && ann.game.is_frozen());

    ann.game.load_ground(true);
    until(&mut [&mut ann, &mut bob], "the ground", |it| {
        !it[0].game.is_frozen()
    });
    assert!(there(&ann));
    // A server lost while the ped is held lets it go.
    let mut cat = Player::join(&server, "cat", By::Itself);
    cat.game.load_ground(false);
    until(&mut [&mut cat], "the third arrives", |it| {
        it[0].game.is_frozen()
    });
    drop(server);
    until(&mut [&mut cat], "the end", |it| {
        it[0].play.session().is_none() && !it[0].game.is_frozen()
    });
}
