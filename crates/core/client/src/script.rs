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
    CallbackError, CefInstallInfo, CssRect, FrameSource, PageId, Screen, UiBackend, UiConfig,
    UiService,
};

use crate::frame::ClientFrame;
use crate::metrics::ClientMetrics;
use game::GameApi;
use packages::Packages;
pub use packages::{FetchEnd, PackageFeed, PageFiles, package_feed};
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
    metrics: Option<ClientMetrics>,
    packages: Option<Packages>,
    page_files: PageFiles,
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
            metrics: None,
            packages: None,
            page_files: PageFiles::default(),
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

    /// Draws the pages of [`show_pages_with`](Self::show_pages_with) on a screen that outlives
    /// these scripts, instead of on what that returned.
    pub fn draw_pages_on(&mut self, screen: &Screen) {
        if let Some(pages) = self.api.pages().as_mut() {
            pages.draw_on(screen);
        }
    }

    /// The files of the pages of the resources that run, for the backend to serve.
    pub fn page_files(&self) -> PageFiles {
        self.page_files.clone()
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
        self.packages = Some(Packages::new(feed, self.page_files()));
    }

    /// Stops what the server ran, takes what the scripts made out of the game and ends the pages.
    /// To be called once per frame when the session is over, until it gives `true`.
    pub fn clear(&mut self) -> bool {
        if let Some(packages) = &mut self.packages {
            packages.stop_all(&mut self.host);
        }
        // Once, and after the scripts stopped: they may still say something to their pages. The
        // browser ends with what the pages stored, and the next session starts its own (ui.md §8).
        if let Some(pages) = self.api.pages().take() {
            pages.leave();
        }
        self.api.forget_convars();
        self.api.advance(|_| false);
        self.api.is_clear()
    }

    /// Takes a message of the control stream. Those that are not for scripts are left alone.
    pub fn hear(&mut self, message: &ControlMessage) {
        // Never held back: a resource that is still to start reads the newest value.
        if let ControlMessage::Convar { name, value } = message {
            return self.api.hear_convar(name, value.as_deref());
        }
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
            if let Some(metrics) = &self.metrics {
                metrics.painted(pages.painted());
            }
        }
        if let Some(metrics) = &self.metrics {
            metrics.script_cpu(report.cpu);
        }
        report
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
