//! What a client does in each frame of the game, in the order of architecture.md ("One client
//! frame").

use std::sync::Arc;

use sixm_common::{EntityId, Tick};
use sixm_game_api::Game;
use sixm_proto::update::InputFrame;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_sync::EntityState;
use sixm_telemetry::{Clock, MonotonicUs};

use crate::entity::{Change, FrameMoves};
use crate::local::{Local, OwnPed};
use crate::position_log::PositionLogs;
use crate::session::Session;

/// What brings the messages of the server, and takes those for it. It never waits.
pub trait Link {
    /// Gives what has arrived to [`ClientFrame::on_control`] and [`ClientFrame::on_datagram`].
    fn deliver(&mut self, frame: &mut ClientFrame);
    /// Takes a state update.
    fn send_update(&mut self, now: MonotonicUs, update: &[u8]);
    /// Takes a message for the control stream.
    fn send_message(&mut self, message: ControlMessage);
}

/// What the player holds down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    /// Movement stick, to the right and forward, each from -1 to 1.
    pub move_axis: [f32; 2],
    /// Pressed buttons, one bit each.
    pub buttons: u16,
}

/// What one frame did, and how long each step took.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameStats {
    /// Reading what the server sent, in µs.
    pub inbound_us: u32,
    /// The own ped: correcting it, reading it, and writing the state update.
    pub local_us: u32,
    /// The entities of the others: spawning and moving them.
    pub remote_us: u32,
    /// Reports to the server and the position logs.
    pub outbound_us: u32,
    /// Datagrams that arrived.
    pub datagrams: u32,
    /// Of those, the ones that could not be read, for instance because they came before the
    /// announcement of an entity.
    pub unreadable: u32,
    /// The tick this frame simulated and wrote an update for. Not every frame has one.
    pub sent: Option<Tick>,
    /// How far the own ped was moved to where the server has it, in metres.
    pub corrected_m: Option<f32>,
    /// The entities of the others.
    pub moves: FrameMoves,
}

impl FrameStats {
    /// How long the frame took, in µs.
    pub fn cost_us(&self) -> u32 {
        self.inbound_us + self.local_us + self.remote_us + self.outbound_us
    }
}

/// Picks the frames that simulate a tick: a game has another rate, and one that changes.
#[derive(Debug)]
struct Pace {
    tick_us: i64,
    /// When the next tick is due. `None` before the first.
    due_us: Option<i64>,
}

impl Pace {
    fn is_due(&mut self, now: MonotonicUs) -> bool {
        let due = self.due_us.unwrap_or(now.0);
        // A frame that comes a little early is nearer than the one after it.
        if now.0 < due - self.tick_us / 4 {
            return false;
        }
        // From tick to tick and not from frame to frame, or the rate would be too low. What a slow
        // game missed is not made up for.
        self.due_us = Some((due + self.tick_us).max(now.0));
        true
    }
}

/// One session, from its `Welcome` on, a frame at a time.
pub struct ClientFrame {
    clock: Arc<dyn Clock>,
    /// Measures the steps, and decides nothing.
    stopwatch: Arc<dyn Clock>,
    session: Session,
    pace: Pace,
    local: Local,
    logs: PositionLogs,
    /// How long an update and its echo took, with up to a tick on the server.
    rtt_us: Option<u32>,
    datagrams: u32,
    unreadable: u32,
}

impl ClientFrame {
    /// Starts at the moment `welcome` arrived. `clock` is what everything goes by. The steps are
    /// measured with `stopwatch`, which is another one when `clock` is that of a replay.
    pub fn new(welcome: &Welcome, clock: Arc<dyn Clock>, stopwatch: Arc<dyn Clock>) -> Self {
        Self {
            session: Session::new(welcome, clock.monotonic_us()),
            pace: Pace {
                tick_us: 1_000_000 / i64::from(welcome.tick_hz.max(1)),
                due_us: None,
            },
            local: Local::default(),
            logs: PositionLogs::default(),
            rtt_us: None,
            datagrams: 0,
            unreadable: 0,
            clock,
            stopwatch,
        }
    }

    /// Writes down where entities are, from now on.
    pub fn log_into(&mut self, logs: PositionLogs) {
        self.logs = logs;
    }

    /// Handles a message of the control stream that arrived at `at`. They have to come in the order
    /// of the stream. Those that are for others than this session are left alone.
    pub fn on_control(&mut self, message: &ControlMessage, at: MonotonicUs) {
        match *message {
            ControlMessage::EntitySpawned {
                entity,
                kind,
                model,
            } => {
                let entity = EntityId::from_bits(entity);
                if let Err(error) = self.session.spawned(entity, kind, model) {
                    tracing::error!(?entity, %error, "entity not taken");
                }
            }
            ControlMessage::EntityExit { entity } => {
                self.session.exited(EntityId::from_bits(entity));
            }
            ControlMessage::OwnershipRevoked { entity, reason } => {
                tracing::warn!(entity, ?reason, "OwnershipRevoked");
                let entity = EntityId::from_bits(entity);
                self.session.revoked(entity);
                self.local.taken_back(entity);
                self.follow(at);
            }
            ControlMessage::TimeSync { server_tick, .. } => {
                self.session.time_sync(Tick(server_tick), at);
            }
            _ => {}
        }
    }

    /// Handles a datagram that arrived at `at`.
    pub fn on_datagram(&mut self, datagram: &[u8], at: MonotonicUs) {
        self.datagrams += 1;
        // One that names an entity whose announcement is on its way cannot be read yet.
        let Ok(echo) = self.session.receive(datagram, at) else {
            self.unreadable += 1;
            return;
        };
        self.follow(at);
        let Some(echo) = echo else {
            return;
        };
        let sent = self.local.sent.find(echo.input);
        if let Some(sent) = sent {
            self.rtt_us = u32::try_from(at.0 - sent.at.0).ok();
        }
        if let Some(log) = &mut self.logs.owner {
            log.echoed(echo, sent);
        }
        self.local.reconcile(echo, self.session.replica());
    }

    /// Runs one frame, after the game simulated its own. `game` is `None` while there is none to
    /// show anything in.
    pub fn advance(
        &mut self,
        game: Option<&dyn Game>,
        held: &Held,
        link: &mut impl Link,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        let now = self.clock.monotonic_us();
        let started = self.stopwatch.monotonic_us();
        link.deliver(self);
        stats.datagrams = std::mem::take(&mut self.datagrams);
        stats.unreadable = std::mem::take(&mut self.unreadable);
        let read = self.stopwatch.monotonic_us();
        stats.corrected_m = game.and_then(|game| self.local.correct(game));
        // The ticks go on, whether there is something to say or not.
        let is_due = self.pace.is_due(now);
        let tick = is_due.then(|| self.session.next_tick(now)).flatten();
        if let (Some(tick), Some(game)) = (tick, game) {
            stats.sent = self.update(tick, now, game, held, link);
        }
        let said = self.stopwatch.monotonic_us();
        stats.moves = self.session.show(game.map(Game::world), now);
        let shown = self.stopwatch.monotonic_us();
        self.report(now, link);
        let done = self.stopwatch.monotonic_us();
        let between = |a: MonotonicUs, b: MonotonicUs| u32::try_from(b.0 - a.0).unwrap_or(0);
        stats.inbound_us = between(started, read);
        stats.local_us = between(read, said);
        stats.remote_us = between(said, shown);
        stats.outbound_us = between(shown, done);
        stats
    }

    /// Tells the server where the own ped is in `tick`. `None` when there is nothing to say: before
    /// the ped is there.
    fn update(
        &mut self,
        tick: Tick,
        now: MonotonicUs,
        game: &dyn Game,
        held: &Held,
        link: &mut impl Link,
    ) -> Option<Tick> {
        let (ped, state) = self.local.state(game)?;
        let input = InputFrame {
            move_axis: held.move_axis,
            camera: [state.yaw, 0.0],
            buttons: held.buttons,
            tick,
        };
        let owned = [(ped.entity, EntityState::Ped(state))];
        if ped.is_own {
            self.local.sent.push(tick, now, &owned);
        }
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let replica = self.session.replica();
        match replica.write_update(&mut buffer, tick, input, &owned) {
            Ok(update) => {
                link.send_update(now, update);
                Some(tick)
            }
            Err(error) => {
                tracing::error!(%error, "state update not written");
                None
            }
        }
    }

    /// Says what became of the entities of the others: to the server, the log, and the exit test.
    fn report(&mut self, now: MonotonicUs, link: &mut impl Link) {
        if let Some(message) = self.session.report(now) {
            link.send_message(message);
        }
        if let Some(log) = &mut self.logs.observer {
            log.frame(&self.session, now, self.rtt_us);
        }
        let server_tick = self.session.clock().server_time(now.0).tick;
        for change in self.session.changes() {
            match change {
                Change::Appeared { entity, after_us } => {
                    tracing::info!(?entity, after_us, "an entity appeared");
                }
                Change::Vanished(entity) => tracing::info!(?entity, "an entity vanished"),
            }
            if let Some(log) = &self.logs.observer {
                log.change(server_tick, change);
            }
        }
    }

    fn follow(&mut self, at: MonotonicUs) {
        let Some((entity, event)) = self.local.follow(self.session.replica()) else {
            return;
        };
        tracing::info!(?entity, ?event, "the own ped");
        if let Some(log) = &self.logs.owner {
            let tick = self.session.clock().server_time(at.0).tick;
            log.event(tick, entity, event);
        }
    }

    /// The ped of this player, once the server said where it is.
    pub fn own_ped(&self) -> Option<&OwnPed> {
        self.local.ped()
    }

    /// The session, and what is known of the world of the server.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The position logs so far.
    pub fn logs(&self) -> &PositionLogs {
        &self.logs
    }

    /// Ends the session, and gives the position logs to finish.
    pub fn into_logs(self) -> PositionLogs {
        self.logs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_keep_their_rate_at_any_frame_rate() {
        for (fps, expected) in [(30, 300), (45, 300), (60, 300), (144, 300), (20, 200)] {
            let mut pace = Pace {
                tick_us: 33_333,
                due_us: None,
            };
            let frame_at = |frame: i64| MonotonicUs(5_000_000 + frame * 1_000_000 / fps);
            let frames: Vec<_> = (0..10 * fps).map(frame_at).collect();
            let ticks: Vec<_> = frames.into_iter().filter(|at| pace.is_due(*at)).collect();
            assert!(
                ticks.len().abs_diff(expected) <= 1,
                "{} ticks at {fps} Hz",
                ticks.len()
            );
            // Never later than one frame.
            let gaps = ticks.windows(2).map(|pair| pair[1].0 - pair[0].0);
            let widest = gaps.max().expect("ticks");
            assert!(
                widest <= 33_333 + 1_000_000 / fps,
                "{widest} us at {fps} Hz"
            );
        }
    }
}
