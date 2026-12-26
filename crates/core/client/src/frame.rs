//! What a client does in each frame of the game, in the order of architecture.md ("One client
//! frame").

use std::sync::Arc;
use std::time::Duration;

use sixm_common::{EntityId, Tick};
use sixm_game_api::{Error, Game, ModelKey, World};
use sixm_proto::control::Seat;
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::update::InputFrame;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, PedFlags, PedState, Welcome};
use sixm_sync::{EntityState, EnvironmentConfig, seat_position};
use sixm_telemetry::position_log::EventKind;
use sixm_telemetry::{Clock, MonotonicUs};

use crate::body::Cleanup;
use crate::entity::{Change, FrameMoves};
use crate::environment::Environment;
use crate::local::{Local, OwnPed};
use crate::metrics::{ClientMetrics, Meter};
use crate::ownership::{SeatRefusal, SeatState, Seats};
use crate::pace::Pace;
use crate::position_log::{ObserverLog, OwnerLog, PositionLogs};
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
    /// The own ped and the vehicle it drives: correcting them, reading them, and writing the state
    /// update. The time of day and the weather too.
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
    /// How far the own ped, or the vehicle it drives, was moved to where the server has it, in
    /// metres.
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

/// One session, from its `Welcome` on, a frame at a time.
pub struct ClientFrame {
    clock: Arc<dyn Clock>,
    /// Measures the steps, and decides nothing.
    stopwatch: Arc<dyn Clock>,
    session: Session,
    pace: Pace,
    environment: Environment,
    /// When it was the time that `environment` says.
    environment_at: MonotonicUs,
    local: Local,
    seats: Seats,
    seat_offsets: [[f32; 3]; SEAT_COUNT],
    logs: PositionLogs,
    /// How long an update and its echo took, with up to a tick on the server.
    rtt_us: Option<u32>,
    datagrams: u32,
    unreadable: u32,
    meter: Option<Meter>,
    /// The game said that it cannot hold all of the single-player world off.
    is_unsuppressed: bool,
}

impl ClientFrame {
    /// Starts at the moment `welcome` arrived. `clock` is what everything goes by. The steps are
    /// measured with `stopwatch`, which is another one when `clock` is that of a replay.
    pub fn new(welcome: &Welcome, clock: Arc<dyn Clock>, stopwatch: Arc<dyn Clock>) -> Self {
        let mut session = Session::new(welcome, clock.monotonic_us());
        session.time_with(Arc::clone(&stopwatch));
        Self {
            session,
            pace: Pace::new(welcome.tick_hz),
            // No message says the rate of the server: a heartbeat corrects another one.
            environment: Environment::new(EnvironmentConfig::default().clock_rate),
            environment_at: clock.monotonic_us(),
            local: Local::default(),
            seats: Seats::default(),
            seat_offsets: [[0.0; 3]; SEAT_COUNT],
            logs: PositionLogs::default(),
            rtt_us: None,
            datagrams: 0,
            unreadable: 0,
            meter: None,
            is_unsuppressed: false,
            clock,
            stopwatch,
        }
    }

    /// Writes down where entities are, from now on.
    pub fn log_into(&mut self, logs: PositionLogs) {
        self.logs = logs;
    }

    /// Counts the entities and the traffic of this session into `metrics`, from now on.
    pub fn count_into(&mut self, metrics: ClientMetrics) {
        self.meter = Some(Meter::new(metrics));
    }

    /// Takes where the seats of a vehicle are, from the build data: to the right, forward and up
    /// from its origin, in metres. All zero until then.
    pub fn set_seat_offsets(&mut self, offsets: [[f32; 3]; SEAT_COUNT]) {
        self.seat_offsets = offsets;
        self.session.set_seat_offsets(offsets);
    }

    /// See [`Session::allow_only`].
    pub fn allow_only(&mut self, models: impl IntoIterator<Item = ModelKey>) {
        self.session.allow_only(models);
    }

    /// Asks the server for a seat. The ped walks on until the answer is there. Who sits somewhere
    /// else gives that seat up. Does nothing while an answer is awaited.
    pub fn enter(&mut self, vehicle: EntityId, seat: Seat) {
        let now = self.clock.monotonic_us();
        self.seats.ask(vehicle, seat, &mut self.session, now);
    }

    /// Leaves the vehicle, or stops waiting for one.
    pub fn leave(&mut self) {
        self.seats.leave(&mut self.session);
    }

    /// Where the player is with a seat. The prompt of a vehicle hides while this is
    /// [`Asking`](SeatState::Asking), and shows no more when it is not.
    pub fn seat(&self) -> SeatState {
        self.seats.state()
    }

    /// Takes why the last attempt failed, to show it once.
    pub fn seat_refusal(&mut self) -> Option<SeatRefusal> {
        self.seats.refusal()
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
                let entity = EntityId::from_bits(entity);
                self.seats.exited(entity, &mut self.session);
                self.session.exited(entity);
            }
            ControlMessage::OwnershipRevoked { entity, reason } => {
                tracing::warn!(entity, ?reason, "OwnershipRevoked");
                let entity = EntityId::from_bits(entity);
                self.session.revoked(entity);
                if self.seats.revoked(entity) {
                    self.event(at, entity, EventKind::OwnershipLost);
                } else {
                    self.local.taken_back(entity);
                }
                self.follow(at);
            }
            ControlMessage::SeatGranted { vehicle, seat, .. } => {
                let vehicle = EntityId::from_bits(vehicle);
                tracing::info!(?vehicle, ?seat, "SeatGranted");
                if self.seats.granted(vehicle, seat, &mut self.session) {
                    self.event(at, vehicle, EventKind::OwnershipGained);
                }
            }
            ControlMessage::SeatDenied {
                vehicle,
                seat,
                reason,
            } => {
                let vehicle = EntityId::from_bits(vehicle);
                self.seats.denied(vehicle, seat, reason);
            }
            ControlMessage::TimeSync { server_tick, .. } => {
                self.session.time_sync(Tick(server_tick), at);
            }
            ControlMessage::Environment {
                version,
                minute_of_day,
                weather,
            } => {
                // It may have waited for a game that stood still.
                self.advance_environment(at);
                self.environment.receive(version, minute_of_day, weather);
            }
            _ => {}
        }
    }

    /// Handles a datagram that arrived at `at`.
    pub fn on_datagram(&mut self, datagram: &[u8], at: MonotonicUs) {
        self.datagrams += 1;
        if let Some(meter) = &mut self.meter {
            meter.received(datagram.len());
        }
        // One that names an entity whose announcement is on its way cannot be read yet.
        let Ok((tick, echo)) = self.session.receive(datagram, at) else {
            self.unreadable += 1;
            return;
        };
        if echo.is_none()
            && let Some(meter) = &mut self.meter
        {
            meter.snapshot(tick, datagram.len());
        }
        self.follow(at);
        let Some(echo) = echo else {
            return;
        };
        let sent = self.local.sent.find(echo.input);
        if let Some(sent) = sent {
            self.rtt_us = u32::try_from(at.0 - sent.at.0).ok();
        }
        if let Some(log) = &mut self.logs.owner {
            // For a round trip after a ped got in or out, the server moves it already, or still. What
            // was sent then was not used.
            let is_attached = |ped: &OwnPed| ped.known.flags.contains(PedFlags::ATTACHED);
            let is_attached = self.local.ped().is_some_and(is_attached);
            log.echoed(echo, sent.filter(|sent| sent.seat.is_some() == is_attached));
        }
        let replica = self.session.replica();
        self.local.reconcile(echo, replica);
        if let Some(vehicle) = self.seats.driven()
            && let Some(by) = self.local.reconcile_vehicle(echo, replica, vehicle)
        {
            self.seats.correction = Some(by);
        }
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
        self.advance_environment(now);
        stats.datagrams = std::mem::take(&mut self.datagrams);
        stats.unreadable = std::mem::take(&mut self.unreadable);
        let read = self.stopwatch.monotonic_us();
        if let Some(game) = game {
            // Before anything of the others is spawned, further down.
            self.hold_world(game.world());
            stats.corrected_m = self.local.correct(game, now);
            let vehicle_m = self.seats.correct(game, &self.session);
            stats.corrected_m = stats.corrected_m.or(vehicle_m);
            self.settle_seat(game, now, link);
            self.local.keep_hold(game, now);
            self.environment.apply(game.world());
        }
        // The ticks go on, whether there is something to say or not.
        let is_due = self.pace.is_due(now);
        let tick = is_due.then(|| self.session.next_tick(now)).flatten();
        if let (Some(tick), Some(game)) = (tick, game) {
            stats.sent = self.update(tick, now, game, held, link);
        }
        let said = self.stopwatch.monotonic_us();
        stats.moves = self.session.show(game.map(Game::world), now);
        let shown = self.stopwatch.monotonic_us();
        if let Some(meter) = &self.meter
            && stats.moves.calls > 0
        {
            meter.written(stats.moves.calls, stats.moves.write_us);
        }
        self.report(now, link);
        self.count(now);
        let done = self.stopwatch.monotonic_us();
        let between = |a: MonotonicUs, b: MonotonicUs| u32::try_from(b.0 - a.0).unwrap_or(0);
        stats.inbound_us = between(started, read);
        stats.local_us = between(read, said);
        stats.remote_us = between(said, shown);
        stats.outbound_us = between(shown, done);
        stats
    }

    /// Whether part of the single-player world goes on around this session, so that the players do
    /// not all see the same (game-adapter.md §14.1).
    pub fn suppression_unavailable(&self) -> bool {
        self.is_unsuppressed
    }

    fn hold_world(&mut self, world: &dyn World) {
        match world.suppress_single_player_state() {
            // While the game loads, the next frame tries again.
            Ok(()) | Err(Error::NotReady(_)) => {}
            Err(error) => {
                if !std::mem::replace(&mut self.is_unsuppressed, true) {
                    tracing::warn!(%error, "not all of the single-player world is held off");
                }
            }
        }
    }

    fn advance_environment(&mut self, to: MonotonicUs) {
        // Never back: a message can come after `to` was read.
        if let Ok(elapsed @ 1..) = u64::try_from(to.0 - self.environment_at.0) {
            self.environment.advance(Duration::from_micros(elapsed));
            self.environment_at = to;
        }
    }

    fn settle_seat(&mut self, game: &dyn Game, now: MonotonicUs, link: &mut impl Link) {
        let is_own = self.local.ped().is_some_and(|ped| ped.is_own);
        self.seats.settle(game, is_own, &mut self.session, now);
        for message in self.seats.outbox() {
            if let ControlMessage::SeatRelease { .. } = message {
                self.local.step_out();
            }
            link.send_message(message);
        }
    }

    /// Tells the server where the own ped is in `tick`, and the vehicle it drives. `None` when there is nothing to say: before
    /// the ped is there.
    fn update(
        &mut self,
        tick: Tick,
        now: MonotonicUs,
        game: &dyn Game,
        held: &Held,
        link: &mut impl Link,
    ) -> Option<Tick> {
        let seat = self.seats.seat();
        let (ped, state) = self.local.state(game, now, seat.is_some())?;
        let input = InputFrame {
            move_axis: held.move_axis,
            camera: [state.yaw, 0.0],
            buttons: held.buttons,
            tick,
        };
        let ped_state = (ped.entity, EntityState::Ped(state));
        let vehicle = self.seats.vehicle(game, &self.session, now);
        let both =
            vehicle.map(|(entity, vehicle)| [ped_state, (entity, EntityState::Vehicle(vehicle))]);
        let owned = both
            .as_ref()
            .map_or(std::slice::from_ref(&ped_state), |it| it);
        self.remember(tick, now, owned, seat, ped.is_own);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let replica = self.session.replica();
        match replica.write_update(&mut buffer, tick, input, owned) {
            Ok(update) => {
                link.send_update(now, update);
                if let Some(meter) = &mut self.meter {
                    meter.sent(update.len());
                }
                Some(tick)
            }
            Err(error) => {
                tracing::error!(%error, "state update not written");
                None
            }
        }
    }

    /// Keeps what was said of the entities this side simulates, for the echo and the log. A
    /// passenger knows less than the driver of where it is, so that is not kept.
    fn remember(
        &mut self,
        tick: Tick,
        now: MonotonicUs,
        said: &[(EntityId, EntityState)],
        seat: Option<Seat>,
        is_own: bool,
    ) {
        let driven = self.seats.driven();
        match *said {
            [
                (ped, EntityState::Ped(state)),
                (vehicle, EntityState::Vehicle(car)),
            ] if driven == Some(vehicle) => {
                let (yaw, offset) = (car.rotation[0], self.seat_offsets[Seat::Driver as usize]);
                let ped_state = PedState {
                    position: seat_position(car.position, yaw, offset),
                    yaw,
                    flags: state.flags.with(PedFlags::ATTACHED),
                    ..state
                };
                let states = [
                    (ped, EntityState::Ped(ped_state)),
                    (vehicle, EntityState::Vehicle(car)),
                ];
                let first = usize::from(!is_own);
                self.local.sent.push(tick, now, &states[first..], seat);
            }
            [ped] if is_own && seat.is_none() => self.local.sent.push(tick, now, &[ped], seat),
            _ => self.local.sent.push(tick, now, &[], seat),
        }
    }

    fn event(&self, at: MonotonicUs, entity: EntityId, event: EventKind) {
        if let Some(log) = &self.logs.owner {
            let tick = self.session.clock().server_time(at.0).tick;
            log.event(tick, entity, event);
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

    fn count(&mut self, now: MonotonicUs) {
        let Some(meter) = &mut self.meter else {
            return;
        };
        let remote = self.session.replica().remote().count();
        let drawn = self.session.remote().visible().count();
        let owner = self.logs.owner.as_ref().map(OwnerLog::stats);
        let observer = self.logs.observer.as_ref().map(ObserverLog::stats);
        let errors = owner.into_iter().chain(observer);
        let errors = errors.map(|stats| stats.write_errors).sum();
        meter.frame(now, remote, drawn, errors);
    }

    fn follow(&mut self, at: MonotonicUs) {
        let changed = self.local.follow(self.session.replica());
        if let Some(ped) = self.local.ped()
            && let Some((tick, _)) =
                (self.session.replica().get(ped.entity)).and_then(|it| it.state)
        {
            let is_attached = ped.known.flags.contains(PedFlags::ATTACHED);
            self.seats.follow(is_attached, tick, &mut self.session);
        }
        if let Some((entity, event)) = changed {
            tracing::info!(?entity, ?event, "the own ped");
            self.event(at, entity, event);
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

    /// The time of day and the weather of the server.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The position logs so far.
    pub fn logs(&self) -> &PositionLogs {
        &self.logs
    }

    /// Lets go of the own ped, should it still be held. Before [`Self::end`].
    pub fn let_go(&mut self, game: &dyn Game) {
        self.local.let_go(game);
    }

    /// Ends the session. Gives the position logs to finish, and what is left of it in the game.
    pub fn end(self) -> (PositionLogs, Cleanup) {
        (self.logs, self.session.end())
    }
}
