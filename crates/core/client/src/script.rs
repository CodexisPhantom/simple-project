//! The client scripts in the frame of the game (scripting.md §4.5, architecture.md "One client
//! frame").

mod game;
mod spawns;

use std::sync::Arc;

use sixm_common::EntityId;
use sixm_game_api::{EntityHandle, Game, ModelKey};
use sixm_scripting::{Config, LuaHost, TickReport};
use sixm_telemetry::Clock;

use crate::frame::ClientFrame;
use crate::metrics::ClientMetrics;
use game::GameApi;

/// The scripts of the resources this client runs, and the game they reach.
///
/// The game calls it once per frame. What starts and stops resources, and what carries their
/// messages, goes to the [`host`](Self::host).
pub struct ClientScripts {
    host: LuaHost,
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
            host: LuaHost::client(config, clock, Arc::clone(&api) as _),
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
        let report = self.host.tick();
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
