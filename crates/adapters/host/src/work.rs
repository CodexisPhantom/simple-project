//! What the client does in a tick, the same in every layer.

use std::sync::{Arc, OnceLock};

use sixm_game_api::{Game, ModelKey, Player};
use sixm_gta6::raw::Process;
use sixm_gta6::{BuildData, Gta6Game};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, SystemClock};

use crate::tick::{Queue, TickStats, Work};
use crate::tour::{self, Tour};

static FRAME_HOOK: OnceLock<MakeFrameHook> = OnceLock::new();

/// What the app does in every frame of the game, on its script thread.
pub type FrameHook = Box<dyn FnMut() + Send>;

/// Makes the [`FrameHook`] for a game, in which scripts may ask for the models given and no other.
pub type MakeFrameHook = fn(&Registry, Arc<dyn Game>, Vec<ModelKey>) -> Option<FrameHook>;

/// Makes the [`FrameHook`] with `make`, once the game is ready. The app sets it before the worker
/// starts.
pub fn set_frame_hook(make: MakeFrameHook) {
    let _ = FRAME_HOOK.set(make);
}

/// What the client does in a tick: the frame of the app, and the state of the player in the log, as
/// often as the server wants it.
pub(crate) struct GameWork<P> {
    game: Arc<Gta6Game<P>>,
    /// The round through the world a developer asked for.
    tour: Option<Tour>,
    /// When the state was read last.
    read_us: i64,
    is_read_due: bool,
    frame: Option<FrameHook>,
}

impl<P: Process> GameWork<P> {
    /// Also makes the hook of the app, if it set one, for `game`, which is of `build`.
    pub fn new(game: Gta6Game<P>, registry: &Registry, build: &BuildData) -> Self
    where
        Gta6Game<P>: Game + 'static,
    {
        let game = Arc::new(game);
        let models = build.models.values().flatten().copied().map(ModelKey);
        let frame = FRAME_HOOK
            .get()
            .and_then(|make| make(registry, Arc::clone(&game) as _, models.collect()));
        let tour = std::env::var(tour::ENV).ok().and_then(|value| {
            let models = tour::parse(&value);
            if models.is_none() {
                tracing::warn!(value, "{} is not two model keys", tour::ENV);
            }
            models.map(Tour::new)
        });
        Self {
            game,
            tour,
            read_us: i64::MIN,
            is_read_due: false,
            frame,
        }
    }
}

impl<P: Process> Work for GameWork<P> {
    unsafe fn begin(&mut self, _: TickStats) {
        /// 30 Hz.
        const READ_EVERY_US: i64 = 33_333;
        // SAFETY: the caller is on the script thread of the game, where the tick is.
        unsafe { self.game.enter() };
        // Outside the budget of the queues: it is the client, and what it asks for waits in them.
        if let Some(frame) = &mut self.frame {
            frame();
        }
        let now = SystemClock.monotonic_us().0;
        self.is_read_due |= now.saturating_sub(self.read_us) >= READ_EVERY_US;
    }

    fn waiting(&self, queue: Queue) -> usize {
        match queue {
            Queue::StateReads => usize::from(self.is_read_due),
            Queue::Polls => self.game.waiting_spawns(),
            Queue::Deletes => self.game.waiting_deletes(),
        }
    }

    fn run_next(&mut self, queue: Queue) {
        match queue {
            Queue::StateReads => {}
            Queue::Polls => return self.game.step_spawn(),
            Queue::Deletes => return self.game.step_delete(),
        }
        self.is_read_due = false;
        self.read_us = SystemClock.monotonic_us().0;
        match Player::state(&*self.game) {
            Ok(state) => tracing::debug!(?state, "local player"),
            Err(error) => tracing::debug!(%error, "no local player"),
        }
        if let Some(tour) = &mut self.tour {
            tour.step(&*self.game, &*self.game, self.read_us);
        }
    }

    fn end(&mut self) {
        self.game.leave();
    }
}
