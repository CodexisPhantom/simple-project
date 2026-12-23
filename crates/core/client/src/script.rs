//! The client scripts in the frame of the game (scripting.md §4.5, architecture.md "One client
//! frame").

mod game;
mod pages;
mod spawns;

use std::sync::Arc;

use sixm_common::EntityId;
use sixm_game_api::{EntityHandle, Game, ModelKey};
use sixm_scripting::{Config, LuaHost, TickReport};
use sixm_telemetry::Clock;
use sixm_ui::{CallbackError, CssRect, PageId, UiBackend, UiConfig};

use crate::frame::ClientFrame;
use crate::metrics::ClientMetrics;
use game::GameApi;
use pages::Pages;

/// The scripts of the resources this client runs, and the game they reach.
///
/// The game calls it once per frame. What starts and stops resources, and what carries their
/// messages, goes to the [`host`](Self::host).
pub struct ClientScripts {
    host: LuaHost,
    clock: Arc<dyn Clock>,
    api: Arc<GameApi>,
    game: Arc<dyn Game>,
    /// The frame of the last tick.
    last: Option<u64>,
    metrics: Option<ClientMetrics>,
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
        }
    }

    /// Never asks the game for a model that is not one of `models`: those of the build data.
    pub fn allow_only(&mut self, models: impl IntoIterator<Item = ModelKey>) {
        self.api.allow_only(models);
    }

    /// Shows the pages of resources with `backend`, each in all of `area`. Without one a script is
    /// told that there are none.
    pub fn show_pages_with(
        &mut self,
        backend: Box<dyn UiBackend>,
        config: &UiConfig,
        area: CssRect,
    ) {
        let clock = Arc::clone(&self.clock);
        *self.api.pages() = Some(Pages::new(backend, config, area, clock));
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
        let host = &self.host;
        self.api.advance(|resource| host.vm(resource).is_some());
        // Not held while scripts run: they reach the pages too.
        if let Some(pages) = self.api.pages().as_mut() {
            pages.begin(&mut self.host);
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

/// The entities of the server that are in the game. The ped of the player is `None`: the game knows
/// which one that is.
fn known(session: &ClientFrame) -> impl Iterator<Item = (EntityId, Option<EntityHandle>)> + '_ {
    let own = session.own_ped().map(|ped| (ped.entity, None));
    let others = session.session().remote().there();
    own.into_iter()
        .chain(others.map(|(entity, handle)| (entity, Some(handle))))
}
