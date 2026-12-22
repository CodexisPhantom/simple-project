//! What a client writes down for the exit test: where its own entities were, and where it showed
//! those of the others (observability.md §6).
//!
//! The two are compared by server tick, and neither side has that at hand. An owner learns from the
//! echo in which tick the server took an update. An observer shows moments between two ticks, and
//! logs where the entity passed on the whole ones.

use std::collections::VecDeque;
use std::path::Path;

use sixm_common::{EntityId, Tick};
use sixm_proto::version::encode_version;
use sixm_proto::{PROTOCOL, PedFlags, Welcome};
use sixm_sync::{EntityState, Shown, Source, between};
use sixm_telemetry::position_log::{
    BuildId, ClockSample, EventKind, EventSample, PeerId, PositionLogHeader, PositionLogStats,
    PositionLogWriter, Sample, SampleFlags, SampleRole, SessionId,
};
use sixm_telemetry::{MonotonicUs, Result};

use crate::entity::Change;
use crate::session::{Echoed, Session};

/// Seat of a sample that is not in a vehicle.
const NO_SEAT: u8 = 255;
/// Updates that wait for their echo: two seconds. One that takes longer is lost.
const WAITING: usize = 64;
/// Ticks between two frames that still are one movement. After a longer pause nobody saw where the
/// entity was in between.
const MAX_STEP: f32 = 3.5;
const CLOCK_EVERY_US: i64 = 1_000_000;

/// What is in the header of a log besides its role.
#[derive(Clone, Debug)]
pub struct LogInfo<'a> {
    /// What the server said.
    pub welcome: &'a Welcome,
    /// The build of the game; a bot has none.
    pub game_build: Option<BuildId>,
    /// The name of the player.
    pub label: &'a str,
    /// When the session started.
    pub start_unix_ms: i64,
}

impl LogInfo<'_> {
    fn create(&self, path: &Path, role: SampleRole) -> Result<PositionLogWriter> {
        let header = PositionLogHeader {
            role,
            protocol_version: u32::from(encode_version(PROTOCOL)),
            tick_rate_hz: u32::from(self.welcome.tick_hz),
            game_build: self.game_build,
            first_tick: self.welcome.server_tick,
            // The server gives its run no name, so logs of one run are known by their directory.
            session: SessionId(0),
            peer: PeerId(self.welcome.session as u16),
            start_unix_ms: self.start_unix_ms,
            label: self.label.to_owned(),
        };
        PositionLogWriter::create(path, header)
    }
}

/// The state of an update that was sent.
#[derive(Debug)]
struct Sent {
    input: u16,
    at: MonotonicUs,
    states: Vec<(EntityId, EntityState)>,
}

/// The log of where the entities were that this client simulates.
pub struct OwnerLog {
    writer: PositionLogWriter,
    /// Oldest first.
    sent: VecDeque<Sent>,
    /// The newest echo.
    echoed: Option<Echoed>,
    rtt_us: Option<u32>,
}

impl OwnerLog {
    /// Creates the file.
    pub fn create(path: &Path, info: &LogInfo<'_>) -> Result<Self> {
        let empty = || Sent {
            input: 0,
            at: MonotonicUs(0),
            states: Vec::with_capacity(4),
        };
        Ok(Self {
            writer: info.create(path, SampleRole::Owner)?,
            sent: (0..WAITING).map(|_| empty()).collect(),
            echoed: None,
            rtt_us: None,
        })
    }

    /// Keeps what an update says until the server took it.
    pub fn sent(&mut self, input: Tick, now: MonotonicUs, states: &[(EntityId, EntityState)]) {
        // The oldest place, with the memory it has.
        let Some(mut sent) = self.sent.pop_front() else {
            return;
        };
        sent.input = input.0 as u16;
        sent.at = now;
        sent.states.clear();
        sent.states.extend_from_slice(states);
        self.sent.push_back(sent);
    }

    /// Writes the update the server took in the tick of this echo.
    ///
    /// A tick is left out in which it took none, and one after an echo that got lost: the update
    /// may be from before. A gap is honest, and a sample of another tick is not.
    pub fn echoed(&mut self, echo: Echoed, now: MonotonicUs) {
        let last = self.echoed;
        if last.is_some_and(|last| echo.tick <= last.tick) {
            return;
        }
        self.echoed = Some(echo);
        let is_new = last
            .is_some_and(|last| last.input != echo.input && last.tick.wrapping_add(1) == echo.tick);
        let mut sent = self.sent.iter().rev();
        let Some(sent) = sent.find(|sent| sent.input == echo.input && !sent.states.is_empty())
        else {
            return;
        };
        if !is_new {
            return;
        }
        self.rtt_us = u32::try_from(now.0 - sent.at.0).ok();
        for (entity, state) in &sent.states {
            let sample = sample(echo.tick, *entity, state, SampleFlags::OWNER_IS_SELF);
            self.writer.sample(&sample);
        }
    }

    /// Writes what happened to an entity of this client.
    pub fn event(&self, tick: Tick, entity: EntityId, event: EventKind) {
        self.writer.event(&event_sample(tick, entity, event));
    }

    /// How long an update and its echo take, with up to a tick on the server. `None` before the
    /// first.
    pub fn rtt_us(&self) -> Option<u32> {
        self.rtt_us
    }

    /// What was written so far.
    pub fn stats(&self) -> PositionLogStats {
        self.writer.stats()
    }

    /// Writes what is left and closes the file.
    pub fn finish(self) -> Result<PositionLogStats> {
        self.writer.finish()
    }
}

/// The log of where this client showed the entities of the others.
pub struct ObserverLog {
    writer: PositionLogWriter,
    /// What the last frame showed, and the one before it.
    last: Vec<(EntityId, Shown)>,
    before: Vec<(EntityId, Shown)>,
    clock_at: Option<MonotonicUs>,
}

impl ObserverLog {
    /// Creates the file.
    pub fn create(path: &Path, info: &LogInfo<'_>) -> Result<Self> {
        let room = usize::from(info.welcome.n_ped) + usize::from(info.welcome.n_vehicle);
        Ok(Self {
            writer: info.create(path, SampleRole::Observer)?,
            last: Vec::with_capacity(room),
            before: Vec::with_capacity(room),
            clock_at: None,
        })
    }

    /// Writes what the frame of `now` showed. To be called after each
    /// [`Session::show`](crate::Session::show). `rtt_us` is what the owner log knows of it.
    pub fn frame(&mut self, session: &Session, now: MonotonicUs, rtt_us: Option<u32>) {
        std::mem::swap(&mut self.last, &mut self.before);
        self.last.clear();
        for (entity, shown) in session.remote().visible() {
            // Before the first state it shows a guess, and there is no tick it could be of.
            if shown.source == Source::Oldest {
                continue;
            }
            self.last.push((entity, shown));
            let mut before = self.before.iter();
            if let Some((_, before)) = before.find(|(other, _)| *other == entity) {
                passed(before, &shown, |tick, state, is_guess| {
                    let flags = if is_guess {
                        SampleFlags::EXTRAPOLATED
                    } else {
                        SampleFlags::default()
                    };
                    self.writer.sample(&sample(tick, entity, state, flags));
                });
            }
        }
        if (self.clock_at).is_none_or(|at| now.0 - at.0 >= CLOCK_EVERY_US) {
            self.clock(session, now, rtt_us);
        }
    }

    /// Writes that an entity appeared or went, in the tick the server is in by then, see
    /// [`Session::clock`](crate::Session::clock).
    pub fn change(&self, tick: Tick, change: Change) {
        let (entity, event) = match change {
            Change::Appeared { entity, .. } => (entity, EventKind::JoinVisible),
            Change::Vanished(entity) => (entity, EventKind::LeaveVisible),
        };
        self.writer.event(&event_sample(tick, entity, event));
    }

    fn clock(&mut self, session: &Session, now: MonotonicUs, rtt_us: Option<u32>) {
        let clock = session.clock();
        let Some(uncertainty_us) = clock.uncertainty_us() else {
            return;
        };
        self.clock_at = Some(now);
        // The fields of the format end at 65 ms. For the uncertainty that is far too much anyway.
        let short = |us: u32| u16::try_from(us).unwrap_or(u16::MAX);
        self.writer.clock(&ClockSample {
            tick: clock.server_time(now.0).tick.0,
            offset_us: clock.offset_us(),
            rtt_us: rtt_us.map_or(0, short),
            uncertainty_us: short(uncertainty_us),
            local_monotonic_us: u64::try_from(now.0).unwrap_or(0),
        });
    }

    /// What was written so far.
    pub fn stats(&self) -> PositionLogStats {
        self.writer.stats()
    }

    /// Writes what is left and closes the file.
    pub fn finish(self) -> Result<PositionLogStats> {
        self.writer.finish()
    }
}

/// Gives the whole ticks an entity passed from one frame to the next, and where it was on each. The
/// eye sees it go straight from one to the other.
fn passed(before: &Shown, now: &Shown, mut write: impl FnMut(Tick, &EntityState, bool)) {
    let step = now.at.after(before.at);
    if !(step > 0.0 && step <= MAX_STEP) {
        return;
    }
    let is_guess = before.source.is_stalled() || now.source.is_stalled();
    let mut tick = before.at.tick;
    if before.at.fraction > 0.0 {
        tick += 1;
    }
    // The one the last frame ended on is written already, but for the very first.
    while now.at.since(tick) >= 0.0 {
        let part = -before.at.since(tick) / step;
        if part > 0.0 {
            let state = between(&before.state, &now.state, part.min(1.0));
            write(tick, &state, is_guess);
        }
        tick += 1;
    }
}

fn event_sample(tick: Tick, entity: EntityId, event: EventKind) -> EventSample {
    EventSample {
        event,
        tick: tick.0,
        entity_index: entity.index(),
        entity_generation: u32::from(entity.generation()),
        // Nothing tells an observer whose ped it sees.
        other_peer: 0,
    }
}

fn sample(tick: Tick, entity: EntityId, state: &EntityState, flags: SampleFlags) -> Sample {
    let (position, heading_rad, speed_mps, seen) = match state {
        EntityState::Ped(ped) => {
            let is_seated = ped.flags.contains(PedFlags::ATTACHED);
            let seen = if is_seated {
                SampleFlags::IN_VEHICLE
            } else {
                SampleFlags::default()
            };
            (ped.position, ped.yaw, ped.speed, seen)
        }
        EntityState::Vehicle(car) => {
            let square: f32 = car.velocity.iter().map(|axis| axis * axis).sum();
            let speed = square.sqrt();
            (car.position, car.rotation[0], speed, SampleFlags::VEHICLE)
        }
    };
    Sample {
        tick: tick.0,
        entity_index: entity.index(),
        entity_generation: u32::from(entity.generation()),
        flags: flags | seen,
        // Seats come with the vehicles (M4-008).
        seat: NO_SEAT,
        position,
        heading_rad,
        speed_mps,
    }
}

#[cfg(test)]
mod tests {
    use sixm_proto::{MovementState, PedState};
    use sixm_sync::TickTime;

    use super::*;

    fn shown(tick: u32, fraction: f32) -> Shown {
        let x = tick as f32 + fraction;
        Shown {
            at: TickTime {
                tick: Tick(tick),
                fraction,
            },
            state: EntityState::Ped(PedState {
                position: [x, 0.0, 0.0],
                yaw: 0.0,
                movement: MovementState::Walk,
                speed: 1.0,
                health: 100,
                flags: PedFlags::ON_FOOT,
            }),
            source: Source::Between,
        }
    }

    /// Walks through the moments, and checks that each tick is where it should be.
    fn ticks(moments: &[(u32, f32)]) -> Vec<u32> {
        let mut ticks = Vec::new();
        for pair in moments.windows(2) {
            let (before, now) = (shown(pair[0].0, pair[0].1), shown(pair[1].0, pair[1].1));
            passed(&before, &now, |tick, state, _| {
                let EntityState::Ped(ped) = state else {
                    panic!("a ped");
                };
                let off = ped.position[0] - tick.0 as f32;
                assert!(off.abs() < 1e-3, "{off} m off at {tick:?}");
                ticks.push(tick.0);
            });
        }
        ticks
    }

    /// The moment shown is in the past by the delay, and that is the tick of the sample: what the
    /// delay hides is not an error.
    #[test]
    fn every_whole_tick_is_written_once() {
        // At 60 Hz, at 24 Hz, on whole ticks, and after a frame that took three ticks.
        assert_eq!(
            ticks(&[(5, 0.2), (5, 0.7), (6, 0.2), (6, 0.7), (7, 0.2)]),
            [6, 7]
        );
        assert_eq!(ticks(&[(5, 0.9), (7, 0.15), (8, 0.4)]), [6, 7, 8]);
        assert_eq!(ticks(&[(5, 0.0), (6, 0.0), (7, 0.0)]), [6, 7]);
        assert_eq!(ticks(&[(5, 0.5), (8, 0.5)]), [6, 7, 8]);
        assert_eq!(ticks(&[(5, 0.5), (9, 0.5), (9, 0.6)]), [0_u32; 0]);
        assert_eq!(ticks(&[(6, 0.5), (6, 0.1), (6, 0.6)]), [0_u32; 0]);
    }
}
