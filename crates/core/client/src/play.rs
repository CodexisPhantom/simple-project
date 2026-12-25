//! What the thread of the game does with the sessions that [`visit`](crate::visit::visit) makes.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use sixm_game_api::Game;
use sixm_proto::Welcome;
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::{Clock, Result};

use crate::body::Cleanup;
use crate::frame::{ClientFrame, Held};
use crate::metrics::ClientMetrics;
use crate::queue::{GameEnd, NetEnd, queues};

/// The two sides of the way from the network to the game. A session goes by `clock`, and what it
/// does is counted in `registry`, also the datagrams that the game did not take in time.
pub fn play(clock: Arc<dyn Clock>, registry: &Registry) -> Result<(Joins, Play)> {
    let dropped = registry.counter("sixm_client_datagrams_dropped_total")?;
    let metrics = ClientMetrics::register(registry)?;
    let (to_game, joined) = channel();
    let joins = Joins {
        to_game,
        clock: Arc::clone(&clock),
        dropped,
    };
    let play = Play {
        joined,
        clock,
        metrics,
        session: None,
        leaving: None,
    };
    Ok((joins, play))
}

/// The side of the network thread, for [`visit`](crate::visit::visit).
pub struct Joins {
    to_game: Sender<(Welcome, GameEnd)>,
    clock: Arc<dyn Clock>,
    dropped: Counter,
}

impl Joins {
    /// Tells the game of a session. It lasts until what this returns is dropped.
    pub(crate) fn join(&self, welcome: Welcome) -> NetEnd {
        let (net, game) = queues(self.dropped);
        // Without a game the other end is dropped here, and the session ends at once.
        let _ = self.to_game.send((welcome, game));
        net
    }

    pub(crate) fn clock(&self) -> &dyn Clock {
        &*self.clock
    }
}

/// The side of the game thread: the session that is on, a frame at a time.
pub struct Play {
    joined: Receiver<(Welcome, GameEnd)>,
    clock: Arc<dyn Clock>,
    metrics: ClientMetrics,
    session: Option<(ClientFrame, GameEnd)>,
    /// What the last session still has in the game.
    leaving: Option<Cleanup>,
}

impl Play {
    /// Runs one frame, to be called once per frame on the thread of the game. It never waits for
    /// the network.
    pub fn frame(&mut self, game: &dyn Game) {
        if let Some(cleanup) = &mut self.leaving
            && cleanup.step(game.world())
        {
            self.leaving = None;
        }
        if let Some((frame, _)) = self.session.take_if(|(_, link)| link.is_over()) {
            self.leaving = Some(frame.end().1);
        }
        // The next session waits until nothing of the last one is left.
        if self.session.is_none()
            && self.leaving.is_none()
            && let Ok((welcome, link)) = self.joined.try_recv()
        {
            let clock = Arc::clone(&self.clock);
            let mut frame = ClientFrame::new(&welcome, clock, Arc::clone(&self.clock));
            frame.count_into(self.metrics);
            self.session = Some((frame, link));
        }
        if let Some((frame, link)) = &mut self.session {
            // shortcut: what the player holds is not read from the game, so the server hears of
            // none. It uses none of it yet.
            frame.advance(Some(game), &Held::default(), link);
        }
    }

    /// The session that is on.
    pub fn session(&self) -> Option<&ClientFrame> {
        self.session.as_ref().map(|(frame, _)| frame)
    }
}
