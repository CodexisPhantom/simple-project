//! The client scripts in the frame of the game (scripting.md §4.5, architecture.md "One client
//! frame").

mod game;
mod packages;
mod pages;
mod spawns;

use std::sync::Arc;

use sixm_common::EntityId;
use sixm_game_api::{EntityHandle, Game, ModelKey};
use sixm_proto::ControlMessage;
use sixm_scripting::{Config, LuaHost, TickReport};
use sixm_security::ResourceId;
use sixm_telemetry::Clock;
use sixm_ui::{
    CallbackError, CefInstallInfo, CssRect, FrameSource, PageId, UiBackend, UiConfig, UiService,
};

use crate::frame::ClientFrame;
use crate::metrics::ClientMetrics;
use game::GameApi;
use packages::Packages;
pub use packages::{FetchEnd, PackageFeed, package_feed};
use pages::Pages;

/// The scripts of the resources this client runs, and the game they reach.
///
/// The game calls it once per frame. With [`run_packages_of`](Self::run_packages_of) it runs what the
/// server runs. Without, what starts and stops resources goes to the [`host`](Self::host).
pub struct ClientScripts {
    host: LuaHost,
    clock: Arc<dyn Clock>,
    api: Arc<GameApi>,
    game: Arc<dyn Game>,
    /// The frame of the last tick.
    last: Option<u64>,
    /// The session of the last tick.
    session: Option<u64>,
    metrics: Option<ClientMetrics>,
    packages: Option<Packages>,
}

impl ClientScripts {
    /// No resource yet. Scripts reach `game`, and their time goes by `clock`.
    pub fn new(config: Config, clock: Arc<dyn Clock>, game: Arc<dyn Game>) -> Self {
        let api = Arc::new(GameApi::new(Arc::clone(&game)));
        Self {
            host: LuaHost::client(config, Arc::clone(&clock), Arc::clone(&api) as _),
            clock,
            api,
            game,
            last: None,
            session: None,
            metrics: None,
            packages: None,
        }
    }

    /// Never asks the game for a model that is not one of `models`: those of the build data.
    pub fn allow_only(&mut self, models: impl IntoIterator<Item = ModelKey>) {
        self.api.allow_only(models);
    }

    /// Shows the pages of resources with `backend`, each in all of `area`. The backend starts from
    /// `install` when the first script uses its page. Without one a script is
    /// told that there are none. Returns what the present hook draws the pages from.
    pub fn show_pages_with(
        &mut self,
        backend: Box<dyn UiBackend>,
        config: &UiConfig,
        install: Option<CefInstallInfo>,
        area: CssRect,
    ) -> Arc<dyn FrameSource> {
        let clock = Arc::clone(&self.clock);
        let mut service = UiService::new(backend, config.clone(), install, area);
        service.set_input_router(Box::new(pages::Hook(Arc::clone(&self.game))));
        let frames = service.frame_source();
        *self.api.pages() = Some(Pages::new(service, clock));
        frames
    }

    /// Takes what a page posted to `https://<host>/__callback/<name>`. Its script runs in the next
    /// frame, and the backend gets the reply for the page and the number given here.
    pub fn page_request(
        &mut self,
        host: &str,
        name: &str,
        body: &[u8],
    ) -> Result<(PageId, u32), CallbackError> {
        let mut pages = self.api.pages();
        let pages = pages.as_mut().ok_or(CallbackError::ResourceStopped)?;
        let (event, page, seq) = pages.request(host, name, body)?;
        pages.take(&mut self.host, event);
        Ok((page, seq))
    }

    /// Measures what scripts cost into `metrics`, from now on.
    pub fn count_into(&mut self, metrics: ClientMetrics) {
        self.metrics = Some(metrics);
    }

    /// Runs what the server of a session runs, from the packages that come in at `feed`. From now on
    /// every message of the server has to go to [`hear`](Self::hear).
    pub fn run_packages_of(&mut self, feed: PackageFeed) {
        self.packages = Some(Packages::new(feed));
    }

    /// Stops what the server ran and takes what the scripts made out of the game. To be called once
    /// per frame when the session is over, until it gives `true`.
    pub fn clear(&mut self) -> bool {
        if let Some(packages) = &mut self.packages {
            packages.stop_all(&mut self.host);
        }
        self.api.advance(|_| false);
        self.api.is_clear()
    }

    /// Takes a message of the control stream. Those that are not for scripts are left alone.
    pub fn hear(&mut self, message: &ControlMessage) {
        if let Some(packages) = &mut self.packages {
            packages.hear(&mut self.host, message);
            if packages.holds(message) {
                return;
            }
        }
        self.host.hear(message);
    }

    /// What the server has to be told since the last time, in order.
    pub fn take_outgoing(&mut self) -> Vec<ControlMessage> {
        let packages = self.packages.as_mut();
        let mut out = packages.map_or_else(Vec::new, |it| std::mem::take(&mut it.outgoing));
        let of_scripts = self.host.take_outgoing();
        out.extend(of_scripts.into_iter().map(|it| it.message));
        out
    }

    /// The resource of this name, while its package from the server runs.
    pub fn running(&self, name: &str) -> Option<ResourceId> {
        self.packages.as_ref()?.running(name)
    }

    /// The host of the resources.
    pub fn host(&mut self) -> &mut LuaHost {
        &mut self.host
    }

    /// Lets the scripts that are due go on. `session` says which entities of the server are where
    /// in the game. Whatever calls it more than once in a frame gets an empty report: the thread of
    /// the game may come by more often (ADR-0021).
    pub fn tick(&mut self, session: Option<&ClientFrame>) -> TickReport {
        let frame = self.game.tick().frame();
        if self.last.replace(frame) == Some(frame) {
            return TickReport::default();
        }
        let number = session.map(ClientFrame::number);
        if std::mem::replace(&mut self.session, number).is_some_and(|last| number != Some(last)) {
            self.leave();
        }
        self.api.follow(session.into_iter().flat_map(known));
        if let Some(packages) = &mut self.packages {
            packages.take_ready(&mut self.host, &*self.clock);
        }
        let host = &self.host;
        self.api.advance(|resource| host.vm(resource).is_some());
        // Not held while scripts run: they reach the pages too.
        if let Some(pages) = self.api.pages().as_mut() {
            pages.begin(&mut self.host, self.game.input());
        }
        let report = self.host.tick();
        if let Some(pages) = self.api.pages().as_mut() {
            pages.end(&mut self.host);
        }
        if let Some(metrics) = &self.metrics {
            metrics.script_cpu(report.cpu);
        }
        report
    }
}

impl ClientScripts {
    /// The session is over, however it ended. The resources of that server stop, and the browser
    /// ends with what their pages stored: the next server gets a new one (ui.md §8).
    fn leave(&mut self) {
        if let Some(packages) = &mut self.packages {
            packages.leave(&mut self.host);
        }
        if let Some(pages) = self.api.pages().as_mut() {
            pages.leave();
        }
    }
}

/// The entities of the server that are in the game. The ped of the player is `None`: the game knows
/// which one that is.
fn known(session: &ClientFrame) -> impl Iterator<Item = (EntityId, Option<EntityHandle>)> + '_ {
    let own = session.own_ped().map(|ped| (ped.entity, None));
    let others = session.session().remote().there();
    own.into_iter()
        .chain(others.map(|(entity, handle)| (entity, Some(handle))))
}
