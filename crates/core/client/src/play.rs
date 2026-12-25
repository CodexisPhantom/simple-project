//! What the thread of the game does with the sessions that [`visit`](crate::visit::visit) makes.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use sixm_game_api::{Game, ModelKey};
use sixm_proto::Welcome;
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::{Clock, Result};

use crate::body::Cleanup;
use crate::frame::{ClientFrame, Held};
use crate::metrics::ClientMetrics;
use crate::queue::{GameEnd, NetEnd, queues};

/// The two sides of the way from the network to the game. A session goes by `clock`, and what it
/// does is counted in `registry`, also the datagrams that the game did not take in time. The game is
/// never asked for a model that is not one of `models`, those of the client's build data, whatever a
/// server names (networking.md §7.6).
pub fn play(
    clock: Arc<dyn Clock>,
    registry: &Registry,
    models: Vec<ModelKey>,
) -> Result<(Joins, Play)> {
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
        models,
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
    pub(crate) joined: Receiver<(Welcome, GameEnd)>,
    clock: Arc<dyn Clock>,
    metrics: ClientMetrics,
    models: Vec<ModelKey>,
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
            // Also after a lost connection.
            game.world().restore_single_player_state();
        }
        // The next session waits until nothing of the last one is left.
        if self.session.is_none()
            && self.leaving.is_none()
            && let Ok((welcome, link)) = self.joined.try_recv()
        {
            let clock = Arc::clone(&self.clock);
            let mut frame = ClientFrame::new(&welcome, clock, Arc::clone(&self.clock));
            frame.count_into(self.metrics);
            frame.allow_only(self.models.iter().copied());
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

#[cfg(test)]
mod tests {
    use sixm_game_api::Vec3;
    use sixm_game_api::fake::FakeGame;
    use sixm_proto::{ControlMessage, EntityKind, MAX_DATAGRAM_PAYLOAD};
    use sixm_telemetry::{MonotonicUs, VirtualClock};

    use super::*;
    use crate::queue::Outgoing;

    #[test]
    fn a_model_the_build_does_not_have_is_not_spawned_and_the_server_hears_of_it() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), Vec3::default());
        let models = vec![ModelKey(7)];
        let (joins, mut play) = play(clock, &Registry::new(), models).expect("new metrics");
        let mut net = joins.join(Welcome {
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
        play.frame(&game);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let refusal = Outgoing::Message(ControlMessage::SpawnFailed { entity: 1 });
        assert_eq!(net.try_next(&mut buffer), Some(refusal));
        assert_eq!(game.entity_count(), 1, "only the ped of the player");
    }

    #[test]
    fn the_players_own_world_comes_back_when_a_session_ends() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), Vec3::default());
        let (joins, mut play) = play(clock, &Registry::new(), Vec::new()).expect("new metrics");
        let welcome = Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        let net = joins.join(welcome);
        play.frame(&game);
        play.frame(&game);
        assert_eq!(game.suppression().held, 2);
        // As the network thread does at a goodbye and at a lost connection.
        drop(net);
        play.frame(&game);
        play.frame(&game);
        assert_eq!(
            (game.suppression().held, game.suppression().restored),
            (0, 1)
        );
    }
}
