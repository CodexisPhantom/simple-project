//! Where to show an entity of another player (networking.md §9): between the states of the
//! snapshots, a little in the past, so that there is nearly always a state on either side.

use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

use sixm_common::Tick;
use sixm_proto::state::PedFlags;
use sixm_proto::{PedState, VehicleState};

use crate::clock::{TickClock, TickTime};
use crate::state::EntityState;

/// States kept of each entity: 400 ms at 20 Hz.
pub const SAMPLES: usize = 8;
/// Farther apart, two states are not the two ends of a movement: the entity was simulated here in
/// between, or not visible.
const MAX_GAP_S: f32 = 0.4;
/// How long a vehicle goes on without news.
const EXTRAPOLATION_S: f32 = 0.1;
/// How long it takes from where an entity was left to where it really is.
const BLEND_S: f32 = 0.1;
/// Arrivals the jitter is measured over: 3 s at 20 Hz.
const ARRIVALS: usize = 64;
/// How much faster or slower than the server the time shown may go while the delay changes. More
/// would show as a jump.
const SLEW: f32 = 0.1;

/// How a state to show was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// It is the oldest one there is: the entity just appeared, and its past is not known.
    Oldest,
    /// It is between two states of the server, or at one.
    Between,
    /// It is beyond the newest one, and the entity goes on with the velocity it had.
    Extrapolated,
    /// It is beyond the newest one, and the entity stays.
    Held,
}

impl Source {
    /// Whether nothing came from the server in time.
    pub const fn is_stalled(self) -> bool {
        matches!(self, Self::Extrapolated | Self::Held)
    }
}

/// What to show of an entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// The moment it is of. The position log compares it with where the owner was then, also when
    /// the state is a guess.
    pub at: TickTime,
    /// The state.
    pub state: EntityState,
    /// Where it comes from.
    pub source: Source,
}

/// The newest states of one entity of another player.
#[derive(Clone, Debug)]
pub struct InterpolationBuffer {
    tick_s: f32,
    /// Oldest first.
    samples: VecDeque<(Tick, EntityState)>,
    last: Option<Shown>,
    /// What was shown when news came after a stall. The way from there is not a jump.
    blend: Option<Shown>,
}

impl InterpolationBuffer {
    /// Knows nothing yet. It allocates here, and not after.
    pub fn new(tick_hz: u16) -> Self {
        Self {
            tick_s: 1.0 / f32::from(tick_hz.max(1)),
            samples: VecDeque::with_capacity(SAMPLES),
            last: None,
            blend: None,
        }
    }

    /// Keeps the state the server had in `tick`. They may come in any order.
    pub fn push(&mut self, tick: Tick, state: &EntityState) {
        if let Some((newest, _)) = self.samples.back()
            && TickTime::from(tick).since(*newest) * self.tick_s > MAX_GAP_S
        {
            self.samples.clear();
        }
        let after = self.samples.iter().rposition(|(other, _)| *other <= tick);
        if let Some(index) = after
            && self.samples[index].0 == tick
        {
            self.samples[index].1 = *state;
            return;
        }
        let mut index = after.map_or(0, |index| index + 1);
        if self.samples.len() == SAMPLES {
            if index == 0 {
                return;
            }
            self.samples.pop_front();
            index -= 1;
        }
        self.samples.insert(index, (tick, *state));
    }

    /// Forgets everything: this side simulates the entity now, or it is gone.
    pub fn clear(&mut self) {
        self.samples.clear();
        self.last = None;
        self.blend = None;
    }

    /// States from the one before `at` to the newest. Two are needed to be between them.
    pub fn depth(&self, at: TickTime) -> usize {
        let to_come = |(tick, _): &&(Tick, EntityState)| at.since(*tick) < 0.0;
        let ahead = self.samples.iter().rev().take_while(to_come).count();
        (ahead + 1).min(self.samples.len())
    }

    /// What to show at `at`, which goes on from one call to the next. `None` while no state is
    /// known.
    pub fn sample(&mut self, at: TickTime) -> Option<Shown> {
        let (mut state, source) = self.find(at)?;
        if let Some(last) = self.last
            && last.source.is_stalled()
            && !source.is_stalled()
        {
            self.blend = Some(last);
        }
        if let Some(from) = self.blend {
            let part = at.after(from.at) * self.tick_s / BLEND_S;
            if part < 1.0 {
                state = interpolate(&from.state, &state, part.max(0.0), Discrete::Second);
            } else {
                self.blend = None;
            }
        }
        let shown = Shown { at, state, source };
        self.last = Some(shown);
        Some(shown)
    }

    fn find(&self, at: TickTime) -> Option<(EntityState, Source)> {
        let (newest, state) = self.samples.back()?;
        let beyond = at.since(*newest) * self.tick_s;
        if beyond > 0.0 {
            return Some(match state {
                EntityState::Ped(_) => (*state, Source::Held),
                EntityState::Vehicle(vehicle) => {
                    let source = if beyond <= EXTRAPOLATION_S {
                        Source::Extrapolated
                    } else {
                        Source::Held
                    };
                    let moved = extrapolate(vehicle, beyond.min(EXTRAPOLATION_S));
                    (EntityState::Vehicle(moved), source)
                }
            });
        }
        let past = |(tick, _): &(Tick, EntityState)| at.since(*tick) >= 0.0;
        let Some(before) = self.samples.iter().rposition(past) else {
            return Some((self.samples.front()?.1, Source::Oldest));
        };
        let (tick, first) = &self.samples[before];
        let Some((next, second)) = self.samples.get(before + 1) else {
            return Some((*first, Source::Between));
        };
        let part = at.since(*tick) / TickTime::from(*next).since(*tick);
        let state = between(first, second, part);
        Some((state, Source::Between))
    }
}

/// Which of two states gives what has nothing in between, such as flags.
#[derive(Clone, Copy)]
enum Discrete {
    First,
    Second,
}

/// The state at `part` of the way from `first` to `second`, from 0 to 1. What has nothing in
/// between, such as flags, is that of `first`.
pub fn between(first: &EntityState, second: &EntityState, part: f32) -> EntityState {
    interpolate(first, second, part, Discrete::First)
}

/// The state at `part` of the way from `first` to `second`.
fn interpolate(
    first: &EntityState,
    second: &EntityState,
    part: f32,
    discrete: Discrete,
) -> EntityState {
    match (first, second) {
        (EntityState::Ped(a), EntityState::Ped(b)) => {
            let rest = match discrete {
                Discrete::First => a,
                Discrete::Second => b,
            };
            let is_attached = |ped: &PedState| ped.flags.contains(PedFlags::ATTACHED);
            if is_attached(a) != is_attached(b) {
                // From the door to the seat is no way that it went.
                return EntityState::Ped(*rest);
            }
            EntityState::Ped(PedState {
                position: mix(a.position, b.position, part),
                yaw: turn(a.yaw, b.yaw, part),
                speed: a.speed + (b.speed - a.speed) * part,
                ..*rest
            })
        }
        (EntityState::Vehicle(a), EntityState::Vehicle(b)) => {
            let rest = match discrete {
                Discrete::First => a,
                Discrete::Second => b,
            };
            EntityState::Vehicle(VehicleState {
                position: mix(a.position, b.position, part),
                rotation: std::array::from_fn(|axis| {
                    turn(a.rotation[axis], b.rotation[axis], part)
                }),
                velocity: mix(a.velocity, b.velocity, part),
                ..*rest
            })
        }
        // An entity keeps its kind.
        _ => *second,
    }
}

fn extrapolate(vehicle: &VehicleState, seconds: f32) -> VehicleState {
    let moved = |axis: usize| vehicle.position[axis] + vehicle.velocity[axis] * seconds;
    VehicleState {
        position: std::array::from_fn(moved),
        ..*vehicle
    }
}

fn mix(a: [f32; 3], b: [f32; 3], part: f32) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * part)
}

/// From one angle to another the short way round, in 0 to 2π.
fn turn(from: f32, to: f32, part: f32) -> f32 {
    let way = (to - from + PI).rem_euclid(TAU) - PI;
    let angle = (from + way * part).rem_euclid(TAU);
    // The remainder of a tiny negative number rounds to 2π itself.
    if angle < TAU { angle } else { 0.0 }
}

/// What the server says of the rates, in its `Welcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rates {
    /// Ticks per second.
    pub tick_hz: u16,
    /// Snapshots per second.
    pub snapshot_hz: u16,
    /// The least a client may stay behind.
    pub interp_delay_ms: u16,
}

/// The moment to show: the time of the server as it arrives here, less the delay that keeps a
/// state ahead of it.
#[derive(Debug)]
pub struct InterpolationClock {
    ticks: TickClock,
    interval_ms: f32,
    floor_ms: f32,
    /// How late the last arrivals were, in µs.
    late: [u32; ARRIVALS],
    /// The ticks those snapshots were of.
    ticks_of_late: [Tick; ARRIVALS],
    arrivals: usize,
    target_ms: f32,
    delay_ms: f32,
    updated_us: i64,
}

impl InterpolationClock {
    /// Starts with the tick of `Welcome`, received at `now_us`.
    pub fn new(rates: &Rates, tick: Tick, now_us: i64) -> Self {
        let interval_ms = 1_000.0 / f32::from(rates.snapshot_hz.max(1));
        let floor_ms = f32::from(rates.interp_delay_ms).max(2.0 * interval_ms);
        Self {
            ticks: TickClock::new(rates.tick_hz, tick, now_us),
            interval_ms,
            floor_ms,
            late: [0; ARRIVALS],
            ticks_of_late: [Tick(0); ARRIVALS],
            arrivals: 0,
            target_ms: floor_ms,
            delay_ms: floor_ms,
            updated_us: now_us,
        }
    }

    /// The server was in `tick` when it sent the `TimeSync` that arrived at `now_us`.
    pub fn time_sync(&mut self, tick: Tick, now_us: i64) {
        self.ticks.heard(tick, now_us);
    }

    /// The server was in `tick` when it sent the snapshot that arrived at `now_us`. How regular
    /// those are decides the delay. To be called for every datagram: those of one snapshot share
    /// its tick, and only the first of them that arrives counts.
    pub fn observe_arrival(&mut self, tick: Tick, now_us: i64) {
        if self.ticks_of_late[..self.arrivals.min(ARRIVALS)].contains(&tick) {
            return;
        }
        self.ticks_of_late[self.arrivals % ARRIVALS] = tick;
        self.late[self.arrivals % ARRIVALS] = self.ticks.heard(tick, now_us);
        self.arrivals += 1;
        let mut late = self.late;
        let late = &mut late[..self.arrivals.min(ARRIVALS)];
        let rank = (late.len() * 95).div_ceil(100) - 1;
        let (_, p95_us, _) = late.select_nth_unstable(rank);
        let jitter_ms = *p95_us as f32 / 1_000.0;
        self.target_ms = (2.0 * self.interval_ms + jitter_ms)
            .min(5.0 * self.interval_ms)
            .max(self.floor_ms);
    }

    /// The moment to show at `now_us`. Goes on from one call to the next, a little slower or
    /// faster than time while the delay changes.
    pub fn render_time(&mut self, now_us: i64) -> TickTime {
        let elapsed_ms = (now_us - self.updated_us).max(0) as f32 / 1_000.0;
        self.updated_us = now_us;
        let step = elapsed_ms * SLEW;
        self.delay_ms += (self.target_ms - self.delay_ms).clamp(-step, step);
        self.ticks.at(now_us, (self.delay_ms * 1_000.0) as i64)
    }

    /// How far [`render_time`](Self::render_time) is behind the newest arrivals.
    pub fn delay_ms(&self) -> f32 {
        self.delay_ms
    }

    /// The time of the server at `now_us`, as it arrives here: behind by the shortest way a
    /// datagram took.
    pub fn server_time(&self, now_us: i64) -> TickTime {
        self.ticks.at(now_us, 0)
    }

    /// The time of the server minus the time here, in µs.
    pub fn offset_us(&self) -> i64 {
        self.ticks.offset_us()
    }

    /// By how much that may be wrong, in µs: how late the best of the last arrivals was. `None`
    /// before the first.
    pub fn uncertainty_us(&self) -> Option<u32> {
        let late = &self.late[..self.arrivals.min(ARRIVALS)];
        late.iter().copied().min()
    }

    /// The next tick to simulate, see [`TickClock::next`].
    pub fn next_tick(&mut self, now_us: i64) -> Option<Tick> {
        self.ticks.next(now_us)
    }
}
