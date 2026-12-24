//! One player without a game: what it hears, and what it says each tick. It knows no socket.

use std::sync::Arc;
use std::time::Duration;

use sixm_client_core::{
    ClientFrame, ClientMetrics, FrameStats, GameEnd, Held, NetEnd, Outgoing, PositionLogs,
};
use sixm_common::Tick;
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, Vec3};
use sixm_proto::control::{Seat, TakebackReason};
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_sync::EntityState;
use sixm_telemetry::metrics::Counter;
use sixm_telemetry::position_log::PositionLogStats;
use sixm_telemetry::{Clock, SystemClock};
use sixm_world::WorldDigest;

use crate::report::Counts;
use crate::scenario::cheat::LEAP_M;
use crate::scenario::ride::{Car, View};
use crate::scenario::{Act, Script, SeatAct};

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
    script: Script,
    /// What the script sees of the cars.
    cars: Vec<Car>,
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
    /// What to say to the server on the control stream.
    pub outbox: Vec<ControlMessage>,
    pub counts: Counts,
}

impl Bot {
    /// Starts at the moment `welcome` arrives. `dropped` counts what the bot was too slow for.
    pub fn new(
        welcome: &Welcome,
        script: Script,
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
            script,
            cars: Vec::new(),
            started_us: now.0,
            frame,
            net,
            queues,
            game: None,
            trail: None,
            ticked: None,
            is_stalled: false,
            dropped,
            outbox: Vec::new(),
            counts: Counts::default(),
            clock,
        }
    }

    /// Counts what a client counts, from now on.
    pub fn count_into(&mut self, metrics: ClientMetrics) {
        self.frame.count_into(metrics);
    }

    /// Handles a message of the control stream.
    pub fn hear(&mut self, message: ControlMessage) {
        self.counts.events_in += u64::from(self.script.hears(&message));
        match &message {
            ControlMessage::PlayerJoined { session, name } => {
                self.counts.players_joined += 1;
                tracing::info!(session, name, "PlayerJoined");
            }
            ControlMessage::PlayerLeft { session, reason } => {
                self.counts.players_left += 1;
                tracing::info!(session, ?reason, "PlayerLeft");
            }
            ControlMessage::EntitySpawned { .. } => self.counts.entered += 1,
            ControlMessage::EntityExit { .. } => self.counts.exited += 1,
            ControlMessage::OwnershipRevoked { reason, .. } => {
                self.counts.take_backs += 1;
                self.counts.silences += u64::from(*reason == TakebackReason::Silent);
                tracing::info!(?reason, "OwnershipRevoked");
            }
            ControlMessage::TimeSync { .. } => self.counts.time_syncs += 1,
            ControlMessage::Environment {
                version,
                minute_of_day,
                weather,
            } => tracing::info!(version, minute_of_day, weather, "Environment"),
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
    /// nothing to say: before the ped is there, or when this side has to wait for the server. What
    /// it says besides is in the `outbox`.
    pub fn tick<'b>(&mut self, buffer: &'b mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<&'b [u8]> {
        self.counts.ticks += 1;
        let elapsed = self.elapsed();
        let ped = self.frame.own_ped().copied();
        let act = if ped.is_some_and(|ped| ped.is_own) {
            self.act(elapsed)
        } else {
            Act::default()
        };
        match act.seat {
            Some(SeatAct::Enter(vehicle, seat)) => self.frame.enter(vehicle, seat),
            Some(SeatAct::Leave) => self.frame.leave(),
            None => {}
        }
        let controls = act.controls;
        if let Some(ped) = ped {
            let [x, y, z] = ped.known.position;
            let clock = &self.clock;
            let begin = || FakeGame::new(Arc::clone(clock), ped.model, Vec3 { x, y, z });
            let game = self.game.get_or_insert_with(begin);
            game.steer(controls);
            game.advance();
            if act.leaps {
                self.counts.cheats += 1;
                leap(game);
            }
        }
        let held = Held {
            move_axis: controls.move_axis,
            buttons: 0,
        };
        let game = self.game.as_ref().map(|game| game as &dyn Game);
        let stats = self.frame.advance(game, &held, &mut self.queues);
        self.count(&stats);
        if let Some(refusal) = self.frame.seat_refusal() {
            self.counts.seat_denials += 1;
            tracing::info!(?refusal, "no seat");
        }
        self.ticked = stats.sent.or(self.ticked);
        self.follow_trail();
        let mut update = None;
        while let Some(outgoing) = self.net.try_next(buffer) {
            match outgoing {
                Outgoing::Update(len) => update = Some(len),
                Outgoing::Message(message) => {
                    if let ControlMessage::SpawnFailed { .. } = message {
                        // The fake game has every model and room for all: this is a bug.
                        tracing::error!(?message, "an entity does not appear");
                    }
                    self.outbox.push(message);
                }
            }
        }
        let events = self.script.says(elapsed);
        self.counts.events_out += events.len() as u64;
        self.outbox.extend(events);
        update.map(|len| &buffer[..len])
    }

    /// What a modified client sends besides `update`, the one of the last tick.
    pub fn besides(&mut self, update: &[u8]) -> impl Iterator<Item = &[u8]> {
        let elapsed = self.elapsed();
        let sent = self.script.besides(elapsed, update);
        sent.inspect(|_| self.counts.cheats += 1)
    }

    /// Since the session began.
    fn elapsed(&self) -> Duration {
        let elapsed = self.clock.monotonic_us().0 - self.started_us;
        Duration::from_micros(u64::try_from(elapsed).unwrap_or(0))
    }

    /// What the player does in this tick.
    fn act(&mut self, elapsed: Duration) -> Act {
        if self.script.is_rider() {
            self.look_for_cars();
        }
        let position = self.trail.map_or([0.0; 3], |trail| trail.end);
        self.script.act(&View {
            elapsed,
            position,
            seat: self.frame.seat(),
            cars: &self.cars,
        })
    }

    fn look_for_cars(&mut self) {
        let session = self.frame.session();
        let world = self.game.as_ref().map(Game::world);
        // Where the game has it: the server is behind.
        let position = |entity| {
            let handle = session.remote().handle(entity)?;
            let position = world?.vehicle(handle).ok()?.position().ok()?;
            Some([position.x, position.y, position.z])
        };
        self.cars.clear();
        let known = session.replica().own().chain(session.replica().remote());
        for known in known {
            let Some((_, EntityState::Vehicle(state))) = known.state else {
                continue;
            };
            self.cars.push(Car {
                entity: known.entity,
                position: position(known.entity).unwrap_or(state.position),
                is_driven: state.occupancy.get(Seat::Driver).is_some(),
                has_passenger: state.occupancy.get(Seat::FrontRight).is_some(),
            });
        }
        self.cars.sort_unstable_by_key(|car| car.entity.index());
    }

    fn count(&mut self, stats: &FrameStats) {
        let counts = &mut self.counts;
        counts.unreadable += u64::from(stats.unreadable);
        counts.corrections += u64::from(stats.corrected_m.is_some());
        // While the server has the own ped back it is no other's.
        let own = self.frame.own_ped().map(|ped| ped.entity);
        let remote = self.frame.session().replica().remote();
        let remote = remote.filter(|it| Some(it.entity) != own).count();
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
        counts.rides += self.script.rides();
        counts.sky = self.game.map(|game| game.sky()).unwrap_or(counts.sky);
        // The fake game goes with the bot, so nothing is left to remove from it.
        let (logs, _) = self.frame.end();
        let finished = logs.finish();
        let finished = finished.map(|stats| {
            counts.log = counts.log.into_iter().chain(stats).reduce(both);
        });
        (counts, finished)
    }
}

/// Puts the ped somewhere else, as a modified game does.
fn leap(game: &FakeGame) {
    let leapt = game.player().and_then(|player| {
        let mut position = player.state()?.position;
        position.x += LEAP_M;
        game.world().ped(player.ped()?)?.set_position(position)
    });
    if let Err(error) = leapt {
        tracing::warn!(%error, "no leap");
    }
}

fn both(a: PositionLogStats, b: PositionLogStats) -> PositionLogStats {
    PositionLogStats {
        written: a.written + b.written,
        dropped: a.dropped + b.dropped,
        waiting: a.waiting + b.waiting,
        write_errors: a.write_errors + b.write_errors,
        bytes: a.bytes + b.bytes,
    }
}

#[cfg(test)]
#[path = "bot/tests.rs"]
mod tests;
