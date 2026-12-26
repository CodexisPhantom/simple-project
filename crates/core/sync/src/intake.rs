//! What a client may send at all, before anything looks at what it says (networking.md §2.4, §7.3
//! and §7.8).
//!
//! A refused message gets no reply, which would tell an attacker what the server checks. It counts
//! against the session like a rejected update: give the reason to
//! [`Validator::refuse`](crate::Validator::refuse).

use sixm_common::Tick;
use sixm_proto::ControlMessage;
use sixm_proto::update::StateUpdateHeader;

use crate::config::Limits;
use crate::validate::RejectReason;

/// Ticks per second, as the unit of [`Bucket`].
const TICKS_PER_SECOND: u32 = 30;

/// What to do with a received message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screened {
    /// Handle it.
    Pass,
    /// Ignore it: it came late or twice, which happens to honest clients.
    Drop,
    /// Ignore it and count it against the session.
    Refuse(RejectReason),
}

/// The messages of one admitted client. Make a new one for each session.
#[derive(Clone, Debug)]
pub struct Intake {
    future_ticks: u32,
    /// The tick of the newest state update, and the input tick in it.
    newest: Option<(Tick, Tick)>,
    seat_requests: Bucket,
    seat_releases: Bucket,
    /// A client that cannot spawn one entity, and one that asks for one, are both rare.
    spawns: Bucket,
    /// When the last flood of datagrams was counted.
    flood_counted: Option<Tick>,
}

impl Intake {
    /// The intake of a client admitted at `now`.
    pub fn new(limits: &Limits, now: Tick) -> Self {
        Self {
            future_ticks: limits.future_ticks,
            newest: None,
            seat_requests: Bucket::full(4, 8, now),
            seat_releases: Bucket::full(4, 8, now),
            spawns: Bucket::full(1, 2, now),
            flood_counted: None,
        }
    }

    /// Screens a state update by its header, before its records are read.
    pub fn state_update(&mut self, header: &StateUpdateHeader, now: Tick) -> Screened {
        if header.tick > now.wrapping_add(self.future_ticks) {
            return Screened::Refuse(RejectReason::Future);
        }
        if let Some((tick, input)) = self.newest {
            // Before the input tick: a datagram that others overtook has an older one too.
            if header.tick <= tick {
                return Screened::Drop;
            }
            if header.input.tick < input {
                return Screened::Refuse(RejectReason::InputTick);
            }
        }
        self.newest = Some((header.tick, header.input.tick));
        Screened::Pass
    }

    /// Screens a message of the control stream.
    pub fn control(&mut self, message: &ControlMessage, now: Tick) -> Screened {
        let bucket = match message {
            ControlMessage::SeatRequest { .. } => &mut self.seat_requests,
            ControlMessage::SeatRelease { .. } => &mut self.seat_releases,
            ControlMessage::SpawnFailed { .. } | ControlMessage::EntityCreateRequest { .. } => {
                &mut self.spawns
            }
            // Their limits come with the transfer itself (M6-027).
            ControlMessage::ResourceWantList { .. }
            | ControlMessage::ResourceTransferFailed { .. } => return Screened::Pass,
            // Named one by one, so that a new message cannot be allowed by accident.
            ControlMessage::Welcome(_)
            | ControlMessage::Reject(_)
            | ControlMessage::PlayerJoined { .. }
            | ControlMessage::PlayerLeft { .. }
            | ControlMessage::EntityExit { .. }
            | ControlMessage::SeatGranted { .. }
            | ControlMessage::SeatDenied { .. }
            | ControlMessage::OwnershipRevoked { .. }
            | ControlMessage::TimeSync { .. }
            | ControlMessage::EntitySpawned { .. }
            | ControlMessage::EntityCreateDenied { .. }
            | ControlMessage::Environment { .. }
            | ControlMessage::ResourceAdvertisement(_)
            | ControlMessage::ResourceStarted { .. }
            | ControlMessage::ResourceStopped { .. }
            | ControlMessage::Convar { .. }
            // Have their own checks, before they would get here.
            | ControlMessage::NetEvent { .. }
            | ControlMessage::StateBag { .. } => {
                return Screened::Refuse(RejectReason::Direction);
            }
        };
        if bucket.take(now) {
            Screened::Pass
        } else {
            Screened::Refuse(RejectReason::Flood)
        }
    }

    /// Call it in each tick in which the client sent more datagrams than it may.
    ///
    /// They are dropped already. This counts against the session once per second, so that a short
    /// burst costs little and a flood that goes on ends in a disconnect.
    pub fn flooded(&mut self, now: Tick) -> Screened {
        let counted = self.flood_counted;
        if counted.is_some_and(|at| now < at.wrapping_add(TICKS_PER_SECOND)) {
            return Screened::Drop;
        }
        self.flood_counted = Some(now);
        Screened::Refuse(RejectReason::Flood)
    }
}

/// A token bucket whose clock is the server tick. A token is [`TICKS_PER_SECOND`] units, so that
/// each tick refills a whole number of them.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    per_second: u32,
    capacity: u32,
    level: u32,
    refilled: Tick,
}

impl Bucket {
    fn full(per_second: u32, burst: u32, now: Tick) -> Self {
        let capacity = burst * TICKS_PER_SECOND;
        Self {
            per_second,
            capacity,
            level: capacity,
            refilled: now,
        }
    }

    fn take(&mut self, now: Tick) -> bool {
        let refill = now.0.wrapping_sub(self.refilled.0);
        self.refilled = now;
        let refill = refill.saturating_mul(self.per_second);
        self.level = self.level.saturating_add(refill).min(self.capacity);
        let allowed = self.level >= TICKS_PER_SECOND;
        if allowed {
            self.level -= TICKS_PER_SECOND;
        }
        allowed
    }
}
