//! Whether a client may move an entity the way it says it did (networking.md §7.3).
//!
//! The checks bound what a modified client can do; they do not detect one. A rejected update
//! changes nothing, so the next snapshot shows the last accepted state again. Only a client that
//! keeps being rejected loses the entity, and only one that never stops is disconnected.

use sixm_common::{ClientId, EntityId, Tick};
use sixm_proto::CoordCodec;
use sixm_proto::control::TakebackReason;
use sixm_telemetry::metrics::Counter;
use sixm_world::{EntityKind, MovementState, Ownership, StateClaim, World};

use crate::config::{Limits, REJECTIONS_TO_DISCONNECT, TICK_HZ, VIOLATIONS_TO_TAKE_BACK};
use crate::ownership::{Notice, OwnershipTable, simulator};

/// One record of a state update, once its handle is resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Update {
    /// Who sent it.
    pub client: ClientId,
    /// What it is about.
    pub entity: EntityId,
    /// The new state.
    pub claim: StateClaim,
    /// The tick the sender simulated it on.
    pub tick: Tick,
}

/// What happened to an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It is in the world now.
    Accept,
    /// It came too late to matter, which happens to honest clients. Nothing is counted.
    Drop,
    /// It breaks a rule. The world keeps the state it had.
    Reject(RejectReason),
    /// It breaks a rule once too often: the entity is frozen and its owner was told.
    Takeback(TakebackReason),
    /// Its sender was rejected so often that it must be disconnected, with the reason
    /// [`LeaveReason::Validation`](sixm_proto::LeaveReason::Validation).
    Disconnect,
}

/// The rule an update breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    /// The sender does not simulate the entity.
    NotOwner,
    /// It moved faster than its kind and movement allow.
    Speed,
    /// It moved farther than any speed explains.
    Teleport,
    /// It cannot get from its last movement state to this one.
    StateChange,
    /// It was simulated too far ahead of the server.
    Future,
    /// A value is not a number, or outside what the wire can carry.
    Range,
    /// Its input is older than the one before.
    InputTick,
    /// Only the server sends this kind of message.
    Direction,
    /// The client sends too much.
    Flood,
}

impl RejectReason {
    /// What the owner is told when it loses the entity over it.
    fn takeback(self) -> TakebackReason {
        match self {
            Self::Speed => TakebackReason::Speed,
            Self::Teleport => TakebackReason::Teleport,
            Self::NotOwner
            | Self::StateChange
            | Self::Future
            | Self::Range
            | Self::InputTick
            | Self::Direction
            | Self::Flood => TakebackReason::StateChange,
        }
    }
}

/// The last `N` times something happened.
#[derive(Clone, Copy, Debug)]
struct Recent<const N: usize> {
    ticks: [Option<Tick>; N],
}

impl<const N: usize> Recent<N> {
    const NEVER: Self = Self { ticks: [None; N] };

    /// Notes that it happened at `now`. True when that makes `N` times within `window` ticks.
    fn note(&mut self, now: Tick, window: u32) -> bool {
        self.ticks.rotate_left(1);
        self.ticks[N - 1] = Some(now);
        self.ticks[0].is_some_and(|first| now < first.wrapping_add(window))
    }

    fn count(&self, now: Tick, window: u32) -> u8 {
        let recent = |tick: &&Option<Tick>| tick.is_some_and(|at| now < at.wrapping_add(window));
        self.ticks.iter().filter(recent).count() as u8
    }
}

/// What a client was refused lately, for the log when it has to go.
#[derive(Clone, Copy, Debug)]
struct Rejections {
    client: ClientId,
    recent: Recent<REJECTIONS_TO_DISCONNECT>,
    /// Of the same ones, the newest last.
    reasons: [Option<RejectReason>; REJECTIONS_TO_DISCONNECT],
    /// The last refused state of an entity it simulates.
    refused: Option<Refused>,
}

/// A state that was refused, and the one it came after.
#[derive(Clone, Copy, Debug)]
struct Refused {
    from: Option<[f32; 3]>,
    to: Option<[f32; 3]>,
    before: Option<MovementState>,
    after: Option<MovementState>,
    ticks: u32,
}

/// What is remembered about an entity between two updates.
#[derive(Clone, Copy, Debug)]
struct Track {
    entity: EntityId,
    /// Who sent the last accepted update.
    sender: ClientId,
    /// Who did before, and until when its last updates may still arrive.
    former: Option<(ClientId, Tick)>,
    violations: Recent<VIOLATIONS_TO_TAKE_BACK>,
    /// Until when a ped that stopped being dead may appear somewhere else, once.
    respawn_until: Option<Tick>,
    /// Whether it was a ped in a seat at the last accepted update.
    was_seated: bool,
}

/// Checks updates and writes the accepted ones to the world. It allocates when created and when a
/// client is rejected for the first time.
#[derive(Debug)]
pub struct Validator {
    limits: Limits,
    /// By entity slot.
    tracks: Vec<Option<Track>>,
    /// Clients with a rejection.
    rejections: Vec<Rejections>,
    rejects: Counter,
}

impl Validator {
    /// `rejects` is the counter `sixm_server_validation_rejects_total`.
    pub fn new(limits: Limits, rejects: Counter) -> Self {
        Self {
            limits,
            tracks: vec![None; sixm_world::MAX_ENTITIES],
            rejections: Vec::with_capacity(usize::from(u8::MAX)),
            rejects,
        }
    }

    /// Applies `update` if every rule allows it. The updates of one tick have to come one by one,
    /// each compared to the state the one before left.
    pub fn receive(
        &mut self,
        world: &mut World,
        table: &mut OwnershipTable,
        update: &Update,
        now: Tick,
        out: &mut Vec<Notice>,
    ) -> Verdict {
        let Update {
            client,
            entity,
            mut claim,
            tick,
        } = *update;
        let Some(last_tick) = world.last_update_tick(entity) else {
            // It was despawned while the update was on its way.
            return Verdict::Drop;
        };
        if tick <= last_tick || self.limits.is_stale(tick, now) {
            return Verdict::Drop;
        }
        if simulator(world, entity) != Some(client) {
            // Lets a former owner show that it agrees with the server again.
            table.accept_update(world, entity, client, &claim);
            if table.was_taken_from(entity, client) || self.was_sender(entity, client, now) {
                return Verdict::Drop;
            }
            return self.refuse(client, now, RejectReason::NotOwner);
        }

        let is_seated = world.attached_to(entity).is_some();
        if is_seated {
            // It is where its vehicle is.
            claim.position = None;
        }
        let track = self.track(entity);
        let jump = if track
            .and_then(|track| track.respawn_until)
            .is_some_and(|until| now < until)
        {
            Jump::Respawn
        } else if !is_seated && track.is_some_and(|track| track.was_seated) {
            Jump::StepOut
        } else {
            Jump::None
        };
        let elapsed = tick.0.wrapping_sub(last_tick.0);
        let elapsed = elapsed.min(self.explained(world, entity, last_tick, now));
        let checked = if tick > now.wrapping_add(self.limits.future_ticks) {
            Err(RejectReason::Future)
        } else {
            check(world, entity, &claim, elapsed, jump, &self.limits)
        };
        let checked = checked.and_then(|motion| {
            world
                .apply(entity, &claim, tick)
                .map(|_| motion)
                .map_err(|_| RejectReason::Range)
        });
        match checked {
            Ok(motion) => {
                table.accept_update(world, entity, client, &claim);
                self.accepted(entity, client, motion, is_seated, now);
                Verdict::Accept
            }
            Err(reason) => self.violation(world, table, update, now, reason, out),
        }
    }

    /// The most ticks since `last_tick` that may explain how far an entity is now.
    ///
    /// An owner that is silent for longer loses the entity, so more time explains nothing. One that
    /// still has it was not heard because the server stood still, and the player went on.
    fn explained(&self, world: &World, entity: EntityId, last_tick: Tick, now: Tick) -> u32 {
        let usual = self.limits.stale_ticks;
        let is_held = world.ownership(entity) == Some(Ownership::Held);
        if is_held && last_tick < now {
            usual.max(now.0.wrapping_sub(last_tick.0))
        } else {
            usual
        }
    }

    /// Forgets the rejections of a client that left, whose id may be given to another one.
    pub fn forget(&mut self, client: ClientId) {
        self.rejections.retain(|rejected| rejected.client != client);
        for track in &mut self.tracks {
            if track.is_some_and(|track| track.sender == client) {
                *track = None;
            }
        }
    }

    /// A broken rule by the owner of an entity.
    fn violation(
        &mut self,
        world: &mut World,
        table: &mut OwnershipTable,
        update: &Update,
        now: Tick,
        reason: RejectReason,
        out: &mut Vec<Notice>,
    ) -> Verdict {
        let window = self.limits.violation_window_ticks;
        let track = self.track_or_new(update.entity, update.client);
        let too_often = track.violations.note(now, window);
        let count = track.violations.count(now, window);
        if too_often {
            track.violations = Recent::NEVER;
        }
        let set = world.set_violations(update.entity, count);
        debug_assert!(set.is_ok(), "{set:?}");

        let verdict = self.refuse(update.client, now, reason);
        let last_tick = world.last_update_tick(update.entity).unwrap_or(update.tick);
        let refused = Refused {
            from: world.position(update.entity),
            to: update.claim.position,
            before: (world.movement_column().get(update.entity.index() as usize)).copied(),
            after: update.claim.movement,
            ticks: update.tick.0.wrapping_sub(last_tick.0),
        };
        let mut rejections = self.rejections.iter_mut();
        if let Some(of_client) = rejections.find(|it| it.client == update.client) {
            of_client.refused = Some(refused);
        }
        if !too_often || verdict == Verdict::Disconnect {
            return verdict;
        }
        let reason = reason.takeback();
        table.freeze(world, update.entity, reason, now, out);
        Verdict::Takeback(reason)
    }

    /// Counts a rejection against the session, also of a message that never got to
    /// [`receive`](Self::receive) (see [`Intake`](crate::Intake)). Only returns
    /// [`Verdict::Reject`] or [`Verdict::Disconnect`].
    pub fn refuse(&mut self, client: ClientId, now: Tick, reason: RejectReason) -> Verdict {
        self.rejects.add(1);
        let known = self.rejections.iter().position(|it| it.client == client);
        let index = known.unwrap_or_else(|| {
            self.rejections.push(Rejections {
                client,
                recent: Recent::NEVER,
                reasons: [None; REJECTIONS_TO_DISCONNECT],
                refused: None,
            });
            self.rejections.len() - 1
        });
        let window = self.limits.rejection_window_ticks;
        let rejections = &mut self.rejections[index];
        rejections.reasons.rotate_left(1);
        rejections.reasons[REJECTIONS_TO_DISCONNECT - 1] = Some(reason);
        if rejections.recent.note(now, window) {
            Verdict::Disconnect
        } else {
            Verdict::Reject(reason)
        }
    }

    /// What `client` was refused last, for whoever has to find out why it was disconnected.
    pub fn refusals(&self, client: ClientId) -> String {
        let Some(of_client) = self.rejections.iter().find(|it| it.client == client) else {
            return String::new();
        };
        let mut counts: Vec<(RejectReason, usize)> = Vec::new();
        for reason in of_client.reasons.iter().flatten() {
            match counts.iter_mut().find(|(known, _)| known == reason) {
                Some((_, count)) => *count += 1,
                None => counts.push((*reason, 1)),
            }
        }
        let counts = counts
            .iter()
            .map(|(reason, count)| format!("{count} {reason:?}"));
        let mut text = counts.collect::<Vec<_>>().join(", ");
        if let Some(it) = of_client.refused {
            let movement =
                |it: Option<MovementState>| it.map_or("?".into(), |it| format!("{it:?}"));
            let place = |it: Option<[f32; 3]>| {
                it.map_or("?".into(), |[x, y, z]| format!("{x:.1} {y:.1} {z:.1}"))
            };
            text.push_str(&format!(
                "; last {} at {} to {} at {} in {} ticks",
                movement(it.before),
                place(it.from),
                movement(it.after),
                place(it.to),
                it.ticks,
            ));
        }
        text
    }

    fn accepted(
        &mut self,
        entity: EntityId,
        client: ClientId,
        motion: Motion,
        is_seated: bool,
        now: Tick,
    ) {
        let respawn_ticks = self.limits.respawn_ticks;
        let in_flight = self.limits.stale_ticks;
        let track = self.track_or_new(entity, client);
        if track.sender != client {
            track.former = Some((track.sender, now.wrapping_add(in_flight)));
            track.sender = client;
            track.violations = Recent::NEVER;
        }
        track.was_seated = is_seated;
        match motion {
            Motion::Usual => {}
            Motion::Respawn { moved: false } => {
                track.respawn_until = Some(now.wrapping_add(respawn_ticks));
            }
            Motion::Respawn { moved: true } => track.respawn_until = None,
        }
    }

    /// Whether `client` moved `entity` so recently that its updates may still be on their way.
    fn was_sender(&self, entity: EntityId, client: ClientId, now: Tick) -> bool {
        self.track(entity).is_some_and(|track| {
            let former = track.former;
            track.sender == client || former.is_some_and(|(id, until)| id == client && now < until)
        })
    }

    fn track(&self, entity: EntityId) -> Option<&Track> {
        self.tracks
            .get(entity.index() as usize)?
            .as_ref()
            .filter(|track| track.entity == entity)
    }

    fn track_or_new(&mut self, entity: EntityId, sender: ClientId) -> &mut Track {
        let slot = entity.index() as usize;
        if slot >= self.tracks.len() {
            self.tracks.resize(slot + 1, None);
        }
        let fresh = Track {
            entity,
            sender,
            former: None,
            violations: Recent::NEVER,
            respawn_until: None,
            was_seated: false,
        };
        let track = self.tracks[slot].get_or_insert(fresh);
        if track.entity != entity {
            *track = fresh;
        }
        track
    }
}

/// A move no speed explains that an entity may make now, once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Jump {
    None,
    /// To anywhere: it is a ped that came back to life a moment ago.
    Respawn,
    /// To beside the vehicle it was in.
    StepOut,
}

/// How an accepted update moved its entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    /// As its speed allows.
    Usual,
    /// It is a ped that came back to life, and that may have used its jump.
    Respawn { moved: bool },
}

/// The rules on the state itself. `elapsed` is the number of ticks the entity had to get there, and
/// `jump` what it may do besides.
fn check(
    world: &World,
    entity: EntityId,
    claim: &StateClaim,
    elapsed: u32,
    jump: Jump,
    limits: &Limits,
) -> Result<Motion, RejectReason> {
    let slot = entity.index() as usize;
    let before = world.movement_column()[slot];
    let after = claim.movement.unwrap_or(before);
    let kind = world.kind_column()[slot];
    let revived = before == MovementState::Dead && after != MovementState::Dead;
    if kind == EntityKind::Ped && after != before {
        let seated = world.attached_to(entity).is_some();
        if after == MovementState::InVehicle && !seated {
            return Err(RejectReason::StateChange);
        }
        // With more than a tick in between, the update that said idle may have been lost.
        if revived && after != MovementState::Idle && elapsed <= 1 {
            return Err(RejectReason::StateChange);
        }
    }

    let usual = if revived {
        Motion::Respawn { moved: false }
    } else {
        Motion::Usual
    };
    let Some(position) = claim.position else {
        return Ok(usual);
    };
    let in_range = |axis: &f32| axis.abs() < CoordCodec::ABSOLUTE.range;
    if !position.iter().all(in_range) {
        return Err(RejectReason::Range);
    }
    let from = world.position_column()[slot];
    let square: f32 = (0..3)
        .map(|axis| (position[axis] - from[axis]).powi(2))
        .sum();
    let distance = square.sqrt();
    let seconds = elapsed as f32 / TICK_HZ;
    let max_speed = match kind {
        EntityKind::Vehicle => limits.vehicle_speed,
        EntityKind::Ped => limits.ped_speed(before).max(limits.ped_speed(after)),
    };
    let allowed = (max_speed * limits.speed_factor + limits.speed_slack) * seconds;
    let steps_out = jump == Jump::StepOut && distance <= limits.step_out_m;
    if distance <= allowed || steps_out {
        Ok(usual)
    } else if revived || jump == Jump::Respawn {
        Ok(Motion::Respawn { moved: true })
    } else if distance > max_speed * seconds + limits.teleport_allowance_m {
        Err(RejectReason::Teleport)
    } else {
        Err(RejectReason::Speed)
    }
}
