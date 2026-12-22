//! The seat of this player, and the vehicle it simulates while it drives (networking.md §7.2, §4
//! flows "Enter a vehicle").
//!
//! The server decides who sits where. This side asks, waits while the ped walks on, and does what
//! the answer says. The game may be faster: a player that got in or out by the controls of the game
//! is noticed, and the server told.

use sixm_common::{EntityId, Tick};
use sixm_game_api::{self as game_api, EntityHandle, Game, Vec3};
use sixm_proto::control::{DenyReason, Seat};
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{ControlMessage, VehicleState};
use sixm_sync::{EntityState, seat_position};
use sixm_telemetry::MonotonicUs;

use crate::session::Session;

/// Every seat, by wire value.
pub(crate) const SEATS: [Seat; SEAT_COUNT] = [
    Seat::Driver,
    Seat::FrontRight,
    Seat::RearLeft,
    Seat::RearRight,
];

/// How long the player waits for an answer (networking.md §4 flows).
const PATIENCE_US: i64 = 1_000_000;
/// How long the server may have the ped outside before it is out. Who changes the seat is outside
/// for a tick, and that echo may come after the answer.
const CHANGE_TICKS: u32 = 10;
/// How far beside the middle of a vehicle a ped is put that has to get out, in metres.
const STEP_OUT_M: f32 = 1.5;

pub(crate) fn seat_in_game(seat: Seat) -> game_api::Seat {
    match seat {
        Seat::Driver => game_api::Seat::Driver,
        Seat::FrontRight => game_api::Seat::FrontRight,
        Seat::RearLeft => game_api::Seat::RearLeft,
        Seat::RearRight => game_api::Seat::RearRight,
    }
}

fn seat_from_game(seat: game_api::Seat) -> Seat {
    match seat {
        game_api::Seat::Driver => Seat::Driver,
        game_api::Seat::FrontRight => Seat::FrontRight,
        game_api::Seat::RearLeft => Seat::RearLeft,
        game_api::Seat::RearRight => Seat::RearRight,
    }
}

/// Where the player is with a seat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeatState {
    /// It walks.
    #[default]
    OnFoot,
    /// It asked, and walks on while the server has not answered.
    Asking {
        /// The vehicle.
        vehicle: EntityId,
        /// The seat it wants.
        seat: Seat,
    },
    /// The server gave it the seat.
    Seated {
        /// The vehicle.
        vehicle: EntityId,
        /// Its seat.
        seat: Seat,
    },
}

/// Why the player stays outside: what the game shows for a vehicle one cannot enter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatRefusal {
    /// The server said no.
    Denied(DenyReason),
    /// The server said nothing in time.
    NoAnswer,
}

/// The vehicle the player simulates, and what it says of it.
#[derive(Clone, Copy, Debug)]
struct Driven {
    /// Where it was in the last update, to know its velocity.
    last: Option<(MonotonicUs, [f32; 3])>,
}

#[derive(Debug, Default)]
pub(crate) struct Seats {
    state: SeatState,
    asked_at: MonotonicUs,
    /// Where the game was told to put the ped.
    put_in: Option<EntityHandle>,
    /// The newest tick in which the server had the ped in a seat.
    attached_at: Option<Tick>,
    /// While the player drives. The server may take the vehicle back and leave the driver in it.
    driven: Option<Driven>,
    /// The ped may still sit in the game, and must not.
    must_step_out: bool,
    refusal: Option<SeatRefusal>,
    /// For the server.
    outbox: Vec<ControlMessage>,
    /// By how much the driven vehicle has to move.
    pub correction: Option<Vec3>,
}

impl Seats {
    pub fn state(&self) -> SeatState {
        self.state
    }

    pub fn refusal(&mut self) -> Option<SeatRefusal> {
        self.refusal.take()
    }

    pub fn outbox(&mut self) -> impl Iterator<Item = ControlMessage> + '_ {
        self.outbox.drain(..)
    }

    /// The seat the player has.
    pub fn seat(&self) -> Option<Seat> {
        match self.state {
            SeatState::Seated { seat, .. } => Some(seat),
            _ => None,
        }
    }

    /// The vehicle this side simulates.
    pub fn driven(&self) -> Option<EntityId> {
        match self.state {
            SeatState::Seated { vehicle, .. } if self.driven.is_some() => Some(vehicle),
            _ => None,
        }
    }

    /// Asks for a seat. Whoever has one gives it up first: the server seats nobody twice.
    pub fn ask(&mut self, vehicle: EntityId, seat: Seat, session: &mut Session, now: MonotonicUs) {
        match self.state {
            // The server denies a second one, and the answer would be taken for that of the first.
            SeatState::Asking { .. } => return,
            SeatState::Seated { .. } => self.give_up(session),
            SeatState::OnFoot => {}
        }
        self.refusal = None;
        self.state = SeatState::Asking { vehicle, seat };
        self.asked_at = now;
        self.outbox.push(ControlMessage::SeatRequest {
            vehicle: vehicle.bits(),
            seat,
        });
    }

    /// Gets out, or stops waiting.
    pub fn leave(&mut self, session: &mut Session) {
        self.give_up(session);
        self.must_step_out = true;
    }

    fn give_up(&mut self, session: &mut Session) {
        if let SeatState::Seated { vehicle, seat } = self.state {
            self.outbox.push(ControlMessage::SeatRelease {
                vehicle: vehicle.bits(),
                seat,
            });
        }
        self.stand_up(session);
    }

    /// The seat is gone, whoever said so.
    fn stand_up(&mut self, session: &mut Session) {
        if let Some(vehicle) = self.driven() {
            session.park(vehicle);
        }
        self.state = SeatState::OnFoot;
        self.put_in = None;
        self.attached_at = None;
        self.driven = None;
        self.correction = None;
    }

    /// Handles a `SeatGranted`. One that comes late still counts: for the server, the ped sits. The
    /// server also sends it to a driver who gets the vehicle back.
    ///
    /// `true` when the player drives from now on.
    pub fn granted(&mut self, vehicle: EntityId, seat: Seat, session: &mut Session) -> bool {
        let granted = SeatState::Seated { vehicle, seat };
        if self.state != granted {
            self.stand_up(session);
            self.state = granted;
        }
        self.must_step_out = false;
        self.refusal = None;
        let is_new = seat == Seat::Driver && self.driven.is_none();
        if is_new {
            self.driven = Some(Driven { last: None });
            session.drive(vehicle);
        }
        is_new
    }

    /// Handles a `SeatDenied`. One nobody waits for any more changes nothing.
    pub fn denied(&mut self, vehicle: EntityId, seat: Seat, reason: DenyReason) {
        if self.state == (SeatState::Asking { vehicle, seat }) {
            self.refuse(SeatRefusal::Denied(reason));
        }
    }

    fn refuse(&mut self, refusal: SeatRefusal) {
        tracing::info!(?refusal, state = ?self.state, "no seat");
        self.state = SeatState::OnFoot;
        self.refusal = Some(refusal);
        self.must_step_out = true;
    }

    /// Handles an `OwnershipRevoked`. `true` when it was the vehicle the player drove, which it
    /// still sits in.
    pub fn revoked(&mut self, entity: EntityId) -> bool {
        let is_driven = self.driven() == Some(entity);
        if is_driven {
            self.driven = None;
            self.correction = None;
        }
        is_driven
    }

    /// Handles an `EntityExit`.
    pub fn exited(&mut self, entity: EntityId, session: &mut Session) {
        if let SeatState::Seated { vehicle, .. } | SeatState::Asking { vehicle, .. } = self.state
            && vehicle == entity
        {
            self.stand_up(session);
        }
    }

    /// Takes over whether the server has the ped in a seat, which its echo says.
    pub fn follow(&mut self, is_attached: bool, tick: Tick, session: &mut Session) {
        if !matches!(self.state, SeatState::Seated { .. }) {
            return;
        }
        if is_attached {
            self.attached_at = Some(tick);
        } else if (self.attached_at).is_some_and(|at| at.wrapping_add(CHANGE_TICKS) < tick) {
            tracing::info!(state = ?self.state, "the server took the seat");
            self.stand_up(session);
            self.must_step_out = true;
        }
    }

    /// Makes the game agree with the server, in every frame. `is_own` says whether this side may
    /// move the ped at all.
    pub fn settle(
        &mut self,
        game: &dyn Game,
        is_own: bool,
        session: &mut Session,
        now: MonotonicUs,
    ) {
        if matches!(self.state, SeatState::Asking { .. }) && now.0 - self.asked_at.0 >= PATIENCE_US
        {
            self.refuse(SeatRefusal::NoAnswer);
        }
        let settled = self.try_settle(game, is_own, session, now);
        if let Err(error) = settled {
            // It is tried again in the next frame.
            tracing::debug!(%error, state = ?self.state, "the seat of the own ped");
        }
    }

    fn try_settle(
        &mut self,
        game: &dyn Game,
        is_own: bool,
        session: &mut Session,
        now: MonotonicUs,
    ) -> game_api::Result<()> {
        let player = game.player()?;
        let sits_in = player.in_vehicle()?;
        if self.must_step_out {
            if let Some((vehicle, seat)) = sits_in {
                step_out(game, vehicle, seat_from_game(seat))?;
            }
            self.must_step_out = false;
            return Ok(());
        }
        match self.state {
            SeatState::Seated { vehicle, seat } => {
                let Some(handle) = session.remote().handle(vehicle) else {
                    return Ok(());
                };
                let place = (handle, seat_in_game(seat));
                if sits_in == Some(place) {
                    self.put_in = Some(handle);
                } else if self.put_in != Some(handle) {
                    let ped = game.world().ped(player.ped()?)?;
                    ped.put_in_vehicle(place.0, place.1)?;
                    self.put_in = Some(handle);
                } else if let Some((other, seat)) = sits_in
                    && other == handle
                {
                    self.ask(vehicle, seat_from_game(seat), session, now);
                } else {
                    // It got out by itself.
                    self.give_up(session);
                }
            }
            SeatState::OnFoot => {
                let entered = sits_in.filter(|_| is_own).and_then(|(handle, seat)| {
                    Some((session.remote().named(handle)?, seat_from_game(seat)))
                });
                if let Some((vehicle, seat)) = entered {
                    self.ask(vehicle, seat, session, now);
                }
            }
            SeatState::Asking { .. } => {}
        }
        Ok(())
    }

    /// Moves the driven vehicle to where the server wants it, and gives how far that was in metres.
    pub fn correct(&mut self, game: &dyn Game, session: &Session) -> Option<f32> {
        let by = self.correction.take()?;
        let handle = session.remote().handle(self.driven()?)?;
        let metres = by.x.hypot(by.y).hypot(by.z);
        tracing::warn!(metres, "the server has the vehicle somewhere else");
        let moved = game.world().vehicle(handle).and_then(|vehicle| {
            let at = vehicle.position()?;
            vehicle.set_position(Vec3 {
                x: at.x + by.x,
                y: at.y + by.y,
                z: at.z + by.z,
            })
        });
        if let Some(driven) = &mut self.driven {
            driven.last = None;
        }
        let failed = |error: &game_api::Error| tracing::error!(%error, "the vehicle stays");
        moved.inspect_err(failed).ok().map(|()| metres)
    }

    /// The state of the vehicle the player sits at the wheel of. While the server has it, that is
    /// what the server says: saying so is how it comes back (networking.md §7.4).
    pub fn vehicle(
        &mut self,
        game: &dyn Game,
        session: &Session,
        now: MonotonicUs,
    ) -> Option<(EntityId, VehicleState)> {
        let SeatState::Seated {
            vehicle,
            seat: Seat::Driver,
        } = self.state
        else {
            return None;
        };
        let known = session.replica().get(vehicle)?.state;
        let Some((_, EntityState::Vehicle(known))) = known else {
            return None;
        };
        let handle = session.remote().handle(vehicle);
        let (Some(driven), Some(handle)) = (&mut self.driven, handle) else {
            return Some((vehicle, known));
        };
        let car = game.world().vehicle(handle).ok()?;
        let (Vec3 { x, y, z }, heading) = (car.position().ok()?, car.heading().ok()?);
        let position = [x, y, z];
        let velocity = driven.last.map_or([0.0; 3], |(at, before)| {
            let seconds = (now.0 - at.0).max(1) as f32 / 1e6;
            std::array::from_fn(|axis| (position[axis] - before[axis]) / seconds)
        });
        driven.last = Some((now, position));
        let [_, pitch, roll] = known.rotation;
        let state = VehicleState {
            position,
            rotation: [heading.0.to_radians(), pitch, roll],
            velocity,
            ..known
        };
        Some((vehicle, state))
    }
}

/// Puts the ped of the player beside the vehicle, on the side of its seat.
fn step_out(game: &dyn Game, vehicle: EntityHandle, seat: Seat) -> game_api::Result<()> {
    let car = game.world().vehicle(vehicle)?;
    let (at, yaw) = (car.position()?, car.heading()?.0.to_radians());
    let side = match seat {
        Seat::Driver | Seat::RearLeft => -STEP_OUT_M,
        Seat::FrontRight | Seat::RearRight => STEP_OUT_M,
    };
    let [x, y, z] = seat_position([at.x, at.y, at.z], yaw, [side, 0.0, 0.0]);
    let ped = game.world().ped(game.player()?.ped()?)?;
    ped.set_position(Vec3 { x, y, z })
}
