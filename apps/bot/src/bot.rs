//! One player without a game: what it hears, and what it says each tick. It knows no socket.

use std::sync::Arc;
use std::time::Duration;

use sixm_client_core::{ClientFrame, FrameStats, GameEnd, Held, NetEnd, Outgoing, PositionLogs};
use sixm_common::Tick;
use sixm_game_api::fake::{Controls, FakeGame};
use sixm_game_api::{Game, Vec3};
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_sync::EntityState;
use sixm_telemetry::metrics::Counter;
use sixm_telemetry::{Clock, SystemClock};
use sixm_world::WorldDigest;

use crate::report::Counts;
use crate::scenario::Scenario;

/// Where the ped appeared, and where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trail {
    pub start: [f32; 3],
    pub end: [f32; 3],
}

/// A player that was admitted. It runs the same frame as a client, over the same queues, once per
/// tick.
pub struct Bot {
    clock: Arc<dyn Clock>,
    session: u32,
    scenario: Scenario,
    started_us: i64,
    frame: ClientFrame,
    net: NetEnd,
    queues: GameEnd,
    /// Begins with the ped of the bot.
    game: Option<FakeGame>,
    trail: Option<Trail>,
    /// The newest tick that was simulated.
    ticked: Option<Tick>,
    /// Whether the last frame had an entity without news in time.
    is_stalled: bool,
    dropped: Counter,
    pub counts: Counts,
}

impl Bot {
    /// Starts at the moment `welcome` arrives. `dropped` counts what the bot was too slow for.
    pub fn new(
        welcome: &Welcome,
        scenario: Scenario,
        logs: PositionLogs,
        clock: Arc<dyn Clock>,
        dropped: Counter,
    ) -> Self {
        let now = clock.monotonic_us();
        // The clock of a bot stands still between two events, and a frame is one.
        let mut frame = ClientFrame::new(welcome, Arc::clone(&clock), Arc::new(SystemClock));
        frame.log_into(logs);
        let (net, queues) = sixm_client_core::queues(dropped);
        Self {
            session: welcome.session,
            scenario,
            started_us: now.0,
            frame,
            net,
            queues,
            game: None,
            trail: None,
            ticked: None,
            is_stalled: false,
            dropped,
            counts: Counts::default(),
            clock,
        }
    }

    /// Handles a message of the control stream.
    pub fn hear(&mut self, message: ControlMessage) {
        match &message {
            ControlMessage::PlayerJoined { session, name } => {
                self.counts.players_joined += 1;
                tracing::info!(session, name, "PlayerJoined");
            }
            ControlMessage::PlayerLeft { session, reason } => {
                self.counts.players_left += 1;
                tracing::info!(session, ?reason, "PlayerLeft");
            }
            ControlMessage::OwnershipRevoked { .. } => self.counts.take_backs += 1,
            ControlMessage::TimeSync { .. } => self.counts.time_syncs += 1,
            _ => {}
        }
        if !self.net.message(self.clock.monotonic_us(), message) {
            tracing::error!("a control message is lost: the bot does not tick");
        }
    }

    /// Handles a datagram of the server.
    pub fn receive(&mut self, datagram: &[u8]) {
        self.counts.datagrams_in += 1;
        self.counts.bytes_in += datagram.len() as u64;
        self.net.datagram(self.clock.monotonic_us(), datagram);
    }

    /// Simulates one tick, and writes the state update to send for it. `None` when there is
    /// nothing to say: before the ped is there, or when this side has to wait for the server.
    pub fn tick<'b>(&mut self, buffer: &'b mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<&'b [u8]> {
        let now = self.clock.monotonic_us();
        self.counts.ticks += 1;
        let elapsed = u64::try_from(now.0 - self.started_us).unwrap_or(0);
        let elapsed = Duration::from_micros(elapsed);
        let ped = self.frame.own_ped().copied();
        let controls = if ped.is_some_and(|ped| ped.is_own) {
            self.scenario.controls(self.session, elapsed)
        } else {
            Controls::default()
        };
        if let Some(ped) = ped {
            let [x, y, z] = ped.known.position;
            let clock = &self.clock;
            let begin = || FakeGame::new(Arc::clone(clock), ped.model, Vec3 { x, y, z });
            let game = self.game.get_or_insert_with(begin);
            game.steer(controls);
            game.advance();
        }
        let held = Held {
            move_axis: controls.move_axis,
            buttons: 0,
        };
        let game = self.game.as_ref().map(|game| game as &dyn Game);
        let stats = self.frame.advance(game, &held, &mut self.queues);
        self.count(&stats);
        self.ticked = stats.sent.or(self.ticked);
        self.follow_trail();
        let mut update = None;
        while let Some(outgoing) = self.net.try_next(buffer) {
            match outgoing {
                Outgoing::Update(len) => update = Some(len),
                // The fake game has every model and room for all: this is a bug.
                Outgoing::Message(message) => {
                    tracing::error!(?message, "an entity does not appear");
                }
            }
        }
        update.map(|len| &buffer[..len])
    }

    fn count(&mut self, stats: &FrameStats) {
        let counts = &mut self.counts;
        counts.unreadable += u64::from(stats.unreadable);
        counts.corrections += u64::from(stats.corrected_m.is_some());
        let remote = self.frame.session().replica().remote().count();
        if remote != counts.remote {
            counts.remote = remote;
            tracing::info!(entities = remote, "remote entities");
        }
        counts.most_remote = counts.most_remote.max(remote);
        let moves = &stats.moves;
        let was_stalled = std::mem::replace(&mut self.is_stalled, moves.stalled > 0);
        if self.is_stalled && !was_stalled {
            tracing::warn!(entities = moves.stalled, "stall: no news in time");
        }
        counts.stalled += moves.stalled as u64;
        counts.least_depth = counts.least_depth.into_iter().chain(moves.depth).min();
        if stats.cost_us() > counts.slowest_frame.cost_us() {
            counts.slowest_frame = *stats;
        }
    }

    fn follow_trail(&mut self) {
        let player = self.game.as_ref().and_then(|game| game.player().ok());
        let Some(state) = player.and_then(|player| player.state().ok()) else {
            return;
        };
        let end = [state.position.x, state.position.y, state.position.z];
        let start = self.trail.map_or(end, |trail| trail.start);
        self.trail = Some(Trail { start, end });
    }

    /// The newest tick that was simulated.
    pub fn ticked(&self) -> Option<Tick> {
        self.ticked
    }

    /// Where the ped was, if there was one.
    pub fn trail(&self) -> Option<Trail> {
        self.trail
    }

    /// A hash of the world as this side shows it.
    pub fn digest(&self) -> WorldDigest {
        let session = self.frame.session();
        let own = session.replica().own();
        let own = own.filter_map(|known| Some((known.entity, known.state?.1)));
        let remote = session.remote().shown();
        let mut entities: Vec<_> = own
            .chain(remote.map(|(entity, shown)| (entity, shown.state)))
            .map(|(entity, state)| {
                let (position, heading, velocity) = match state {
                    // The way a ped faces is hashed as its heading.
                    EntityState::Ped(ped) => (ped.position, ped.yaw, [ped.speed, 0.0, 0.0]),
                    EntityState::Vehicle(vehicle) => {
                        (vehicle.position, vehicle.rotation[0], vehicle.velocity)
                    }
                };
                (entity, position, heading, velocity)
            })
            .collect();
        entities.sort_unstable_by_key(|(entity, ..)| entity.index());
        WorldDigest::new(self.ticked.unwrap_or(Tick(0)), entities)
    }

    /// Ends the position logs.
    pub fn finish(self) -> (Counts, sixm_telemetry::Result<()>) {
        let mut counts = self.counts;
        counts.dropped = self.dropped.get();
        let finished = self.frame.into_logs().finish();
        let finished = finished.map(|stats| counts.log = stats);
        (counts, finished)
    }
}

#[cfg(test)]
#[path = "bot/tests.rs"]
mod tests;
