//! What the thread of the game does with the sessions that [`visit`](crate::visit::visit) makes.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use sixm_game_api::{Game, ModelKey};
use sixm_net::{Fingerprint, QuinnConnection};
use sixm_proto::{ControlMessage, Welcome};
use sixm_resources::{Cache, ClientTrust, Config, Session as Transfers};
use sixm_scripting::Config as ScriptConfig;
use sixm_security::ResourceMode;
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::{Clock, MonotonicUs, Result};
use sixm_ui::{CssRect, FrameSource, Screen, UiBackend, UiConfig};
use tokio::task::JoinHandle;

use crate::body::Cleanup;
use crate::frame::{ClientFrame, Held, Link};
use crate::metrics::ClientMetrics;
use crate::queue::{GameEnd, NetEnd, queues};
use crate::script::{ClientScripts, FetchEnd, PackageFeed, PageFiles, package_feed};
use crate::visit::Side;

/// Makes the browser of the pages of one session, which serves them out of the [`PageFiles`].
pub type NewBrowser = Box<dyn FnMut(PageFiles) -> Box<dyn UiBackend> + Send>;

/// The pages' room until the present hook has said how large the window is.
const AREA: CssRect = CssRect {
    x: 0.0,
    y: 0.0,
    width: 1280.0,
    height: 720.0,
};

/// The two sides of the way from the network to the game.
///
/// A session goes by `clock`, and what it does is counted in `registry`, also the datagrams that the
/// game did not take in time. It is shown in `game`. Neither a server nor its scripts make the game
/// be asked for a model that is not one of `models`, those of the client's build data
/// (networking.md §7.6). What servers send is kept under `root`, the data folder of SixM, and what
/// the player trusts is read from there.
pub fn play(
    clock: Arc<dyn Clock>,
    registry: &Registry,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
    root: PathBuf,
) -> Result<(Joins, Play)> {
    let dropped = registry.counter("sixm_client_datagrams_dropped_total")?;
    let metrics = ClientMetrics::register(registry)?;
    let (to_game, joined) = channel();
    let joins = Joins {
        to_game,
        clock: Arc::clone(&clock),
        dropped,
        root,
    };
    let play = Play {
        joined,
        clock,
        metrics,
        game,
        models,
        session: None,
        leaving: None,
        pages: None,
    };
    Ok((joins, play))
}

/// The side of the network thread, for [`visit`](crate::visit::visit).
pub struct Joins {
    to_game: Sender<(Welcome, GameEnd, PackageFeed)>,
    clock: Arc<dyn Clock>,
    dropped: Counter,
    root: PathBuf,
}

/// What gets the packages of the server of one session.
pub(crate) type Packages = (Transfers, Arc<Mutex<Cache>>);

/// Where the packages of the session `id` of the server with the key `server` go, and whose word
/// is taken for them. The error says what the player has to look after.
pub(crate) fn packages(
    root: &Path,
    clock: &Arc<dyn Clock>,
    id: u32,
    server: Fingerprint,
) -> std::result::Result<Packages, String> {
    let file = root.join("trust").join("publishers.toml");
    let trust = match fs::read_to_string(&file) {
        Ok(text) => ClientTrust::parse(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(ClientTrust::default()),
        Err(error) => Err(error.to_string()),
    };
    // Without the list the player wrote, nothing of a server runs.
    let trust = trust.map_err(|error| format!("{}: {error}", file.display()))?;
    let config = Config::for_root(root);
    let cache = Cache::open(&config, Arc::clone(clock))
        .map_err(|error| format!("the cache of packages cannot be opened: {error}"))?;
    let session = Transfers {
        id,
        server,
        trust,
        // shortcut: no player is a developer of a resource yet; read it from the config then.
        mode: ResourceMode::Strict,
        config,
    };
    Ok((session, Arc::new(Mutex::new(cache))))
}

impl Joins {
    /// Tells the game of a session. It lasts until the [`NetEnd`] is dropped. The [`FetchEnd`] is to
    /// be run meanwhile.
    pub(crate) fn join(&self, welcome: Welcome) -> (NetEnd, FetchEnd) {
        let (net, game) = queues(self.dropped);
        let (feed, transfers) = package_feed();
        // Without a game the other end is dropped here, and the session ends at once.
        let _ = self.to_game.send((welcome, game, feed));
        (net, transfers)
    }
}

impl Side for Joins {
    type Net = NetEnd;

    fn clock(&self) -> &dyn Clock {
        &*self.clock
    }

    fn join(
        &self,
        welcome: Welcome,
        key: Fingerprint,
        conn: &QuinnConnection,
    ) -> std::result::Result<(NetEnd, JoinHandle<()>), String> {
        let (session, cache) = packages(&self.root, &self.clock, welcome.session, key)?;
        let (net, transfers) = self.join(welcome);
        let fetching = tokio::spawn(transfers.fetch(conn.clone(), session, cache));
        Ok((net, fetching))
    }
}

/// The side of the game thread: the session that is on, a frame at a time.
pub struct Play {
    pub(crate) joined: Receiver<(Welcome, GameEnd, PackageFeed)>,
    clock: Arc<dyn Clock>,
    metrics: ClientMetrics,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
    session: Option<(ClientFrame, GameEnd, ClientScripts)>,
    /// What the last session still has in the game: entities of the others, and of its scripts.
    leaving: Option<(Cleanup, ClientScripts)>,
    pages: Option<(Screen, NewBrowser)>,
}

impl Play {
    /// Shows the pages of the resources of each session from now on, with a browser that `browser`
    /// makes for it. There is never more than one: the last one is gone before the next is made.
    /// Returns what the present hook draws the pages from, in all sessions.
    pub fn show_pages_with(&mut self, browser: NewBrowser) -> Arc<dyn FrameSource> {
        let screen = Screen::new();
        let source = screen.frame_source();
        self.pages = Some((screen, browser));
        source
    }

    /// Runs one frame, to be called once per frame on the thread of the game. It never waits for
    /// the network.
    pub fn frame(&mut self) {
        if let Some((others, scripts)) = &mut self.leaving {
            let are_gone = others.step(self.game.world());
            if scripts.clear() && are_gone {
                self.leaving = None;
            }
        }
        if let Some((mut frame, _, scripts)) = self.session.take_if(|(_, link, _)| link.is_over()) {
            frame.let_go(&*self.game);
            self.leaving = Some((frame.end().1, scripts));
            // Also after a lost connection.
            self.game.world().restore_single_player_state();
        }
        // The next session waits until nothing of the last one is left.
        if self.session.is_none()
            && self.leaving.is_none()
            && let Ok((welcome, link, feed)) = self.joined.try_recv()
        {
            let clock = Arc::clone(&self.clock);
            let mut frame = ClientFrame::new(&welcome, clock, Arc::clone(&self.clock));
            frame.count_into(self.metrics);
            let (config, clock) = (ScriptConfig::default(), Arc::clone(&self.clock));
            let mut scripts = ClientScripts::new(config, clock, Arc::clone(&self.game));
            frame.allow_only(self.models.iter().copied());
            scripts.allow_only(self.models.iter().copied());
            scripts.count_into(self.metrics);
            scripts.run_packages_of(feed);
            if let Some((screen, browser)) = &mut self.pages {
                let backend = browser(scripts.page_files());
                // The backend checks the bundle itself, when a script first uses its page.
                scripts.show_pages_with(backend, &UiConfig::default(), None, AREA);
                scripts.draw_pages_on(screen);
            }
            self.session = Some((frame, link, scripts));
        }
        if let Some((frame, link, scripts)) = &mut self.session {
            // shortcut: what the player holds is not read from the game, so the server hears of
            // none. It uses none of it yet.
            let mut heard = Heard { link, scripts };
            frame.advance(Some(&*self.game), &Held::default(), &mut heard);
            scripts.tick(Some(frame));
            for message in scripts.take_outgoing() {
                link.send_message(message);
            }
        }
    }

    /// The session that is on.
    pub fn session(&self) -> Option<&ClientFrame> {
        self.session.as_ref().map(|(frame, ..)| frame)
    }
}

/// The way to the server, on which the scripts hear every message too.
struct Heard<'a> {
    link: &'a mut GameEnd,
    scripts: &'a mut ClientScripts,
}

impl Link for Heard<'_> {
    fn deliver(&mut self, frame: &mut ClientFrame) {
        let scripts = &mut *self.scripts;
        self.link
            .deliver_to(frame, &mut |message| scripts.hear(message));
    }

    fn send_update(&mut self, now: MonotonicUs, update: &[u8]) {
        self.link.send_update(now, update);
    }

    fn send_message(&mut self, message: ControlMessage) {
        self.link.send_message(message);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sixm_game_api::Vec3;
    use sixm_game_api::fake::FakeGame;
    use sixm_proto::{ControlMessage, EntityKind, MAX_DATAGRAM_PAYLOAD};
    use sixm_telemetry::{MonotonicUs, VirtualClock};
    use sixm_ui::MockBackend;

    use super::*;
    use crate::queue::Outgoing;

    #[test]
    fn a_model_the_build_does_not_have_is_not_spawned_and_the_server_hears_of_it() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), Vec3::default());
        let game = Arc::new(game);
        let models = vec![ModelKey(7)];
        let root = std::env::temp_dir();
        let shown = Arc::clone(&game) as _;
        let (joins, mut play) =
            play(clock, &Registry::new(), shown, models, root).expect("new metrics");
        let (mut net, _packages) = joins.join(Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        });
        // Already there when the first frame picks the session up.
        let named = ControlMessage::EntitySpawned {
            entity: 1,
            kind: EntityKind::Ped,
            model: 8,
        };
        assert!(net.message(MonotonicUs(0), named));
        play.frame();
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let refusal = Outgoing::Message(ControlMessage::SpawnFailed { entity: 1 });
        assert_eq!(net.try_next(&mut buffer), Some(refusal));
        assert_eq!(game.entity_count(), 1, "only the ped of the player");
    }

    #[test]
    fn the_players_own_world_comes_back_when_a_session_ends() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), Vec3::default());
        let game = Arc::new(game);
        let (shown, root) = (Arc::clone(&game) as _, std::env::temp_dir());
        let (joins, mut play) =
            play(clock, &Registry::new(), shown, Vec::new(), root).expect("new metrics");
        let (net, _packages) = joins.join(Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        });
        play.frame();
        play.frame();
        assert_eq!(game.suppression().held, 2);
        // As the network thread does at a goodbye and at a lost connection.
        drop(net);
        play.frame();
        play.frame();
        assert_eq!(
            (game.suppression().held, game.suppression().restored),
            (0, 1)
        );
    }

    #[test]
    fn each_session_has_a_browser_of_its_own() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), Vec3::default());
        let (game, root) = (Arc::new(game) as _, std::env::temp_dir());
        let (joins, mut play) =
            play(clock, &Registry::new(), game, Vec::new(), root).expect("new metrics");
        let made = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&made);
        let source = play.show_pages_with(Box::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
            Box::new(MockBackend::new())
        }));
        for session in 1..=2 {
            let (net, _packages) = joins.join(Welcome {
                session,
                server_tick: 0,
                tick_hz: 30,
                snapshot_hz: 20,
                n_ped: 64,
                n_vehicle: 16,
                interp_delay_ms: 100,
                datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
                routing_bucket: 0,
            });
            play.frame();
            play.frame();
            assert_eq!(made.load(Ordering::Relaxed), session as usize);
            drop(net);
            for _ in 0..5 {
                play.frame();
            }
        }
        // No page was used, so there is nothing to draw.
        assert!(!source.has_content());
    }
}
