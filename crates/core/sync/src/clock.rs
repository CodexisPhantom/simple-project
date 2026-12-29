//! Which tick the server is in, as far as a client can tell (networking.md §4).

use sixm_common::Tick;

/// Ticks the count may be off before it jumps. Below that it stays regular: a tick that is
/// skipped is a hole in the position log.
const TOLERANCE: i64 = 2;
/// How fast an old measurement loses its weight, in µs per second. More than two clocks differ,
/// and little next to a tick.
const FORGET_US_PER_S: i64 = 500;

/// A moment of the server's time: a tick, and the part of the next one that went by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickTime {
    /// The last whole tick.
    pub tick: Tick,
    /// From 0 to 1, without the 1.
    pub fraction: f32,
}

impl TickTime {
    /// Ticks since `tick`; negative when it is still to come.
    pub fn since(self, tick: Tick) -> f32 {
        self.tick.0.wrapping_sub(tick.0).cast_signed() as f32 + self.fraction
    }

    /// Ticks since `earlier`.
    pub fn after(self, earlier: Self) -> f32 {
        self.since(earlier.tick) - earlier.fraction
    }
}

impl From<Tick> for TickTime {
    fn from(tick: Tick) -> Self {
        Self {
            tick,
            fraction: 0.0,
        }
    }
}

/// Counts the ticks of the server from what it sends.
///
/// Everything the server says is late by the way it took, so the earliest arrival is the best
/// measurement. The count stays behind the server by that shortest way, and never runs ahead.
#[derive(Debug)]
pub struct TickClock {
    tick_us: i64,
    /// The first tick heard of; the times below count from it.
    origin: Tick,
    /// Time of the server minus time here, as far as it is known.
    offset_us: i64,
    measured_us: i64,
    /// The last tick given, and when.
    last: Option<(i64, i64)>,
}

impl TickClock {
    /// Starts with the tick of `Welcome`, received at `now_us`.
    pub fn new(tick_hz: u16, tick: Tick, now_us: i64) -> Self {
        Self {
            tick_us: 1_000_000 / i64::from(tick_hz.max(1)),
            origin: tick,
            offset_us: -now_us,
            measured_us: now_us,
            last: None,
        }
    }

    /// The server was in `tick` when it sent what arrived at `now_us`. Gives by how much that was
    /// later than the earliest arrival, in µs.
    pub fn heard(&mut self, tick: Tick, now_us: i64) -> u32 {
        let ticks = i64::from(tick.0.wrapping_sub(self.origin.0).cast_signed());
        let offset = ticks * self.tick_us - now_us;
        // What waited for a game that loaded arrived before the clock started: nothing to forget.
        let passed_us = (now_us - self.measured_us).max(0);
        let forgotten = passed_us * FORGET_US_PER_S / 1_000_000;
        self.offset_us = offset.max(self.offset_us - forgotten);
        // Many arrivals in a row would each forget less than 1 µs, and so nothing in all.
        if forgotten > 0 {
            self.measured_us = now_us;
        }
        u32::try_from(self.offset_us - offset).unwrap_or(u32::MAX)
    }

    /// The time of the server `ago_us` before `now_us`.
    pub fn at(&self, now_us: i64, ago_us: i64) -> TickTime {
        let time = now_us - ago_us + self.offset_us;
        let ticks = time.div_euclid(self.tick_us);
        TickTime {
            tick: self.origin.wrapping_add(ticks as u32),
            fraction: time.rem_euclid(self.tick_us) as f32 / self.tick_us as f32,
        }
    }

    /// The time of the server minus the time here, in µs, as far as it is known.
    pub fn offset_us(&self) -> i64 {
        let origin = i64::from(self.origin.0) * self.tick_us;
        origin + self.offset_us
    }

    /// The next tick to simulate. To be called once per tick; `None` when this side ran ahead and
    /// has to wait for one.
    ///
    /// After a pause it is as many ticks later as the pause was long: what moved meanwhile would
    /// be too fast for the server otherwise.
    pub fn next(&mut self, now_us: i64) -> Option<Tick> {
        let estimate = (now_us + self.offset_us).div_euclid(self.tick_us);
        let next = match self.last {
            Some((last, _)) if last + 1 > estimate + TOLERANCE => return None,
            Some((last, at_us)) => {
                let passed = (now_us - at_us + self.tick_us / 2).div_euclid(self.tick_us);
                let next = (last + passed.max(1)).min(estimate + TOLERANCE);
                if next >= estimate - TOLERANCE {
                    next
                } else {
                    estimate
                }
            }
            None => estimate,
        };
        self.last = Some((next, now_us));
        Some(self.origin.wrapping_add(next as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK_US: i64 = 33_333;

    /// Runs ten minutes with a clock that is `drift` µs per second fast. Gives the ticks this side
    /// was behind at worst and at best, and the calls without the next tick.
    fn run(drift: i64) -> (i64, i64, usize) {
        let mut clock = TickClock::new(30, Tick(u32::MAX - 100), 7_000_000);
        let (mut worst, mut best, mut jumps) = (i64::MIN, i64::MAX, 0);
        let mut last = None;
        for tick in 0..18_000_i64 {
            let here = |us: i64| 7_000_000 + us + us / 1_000_000 * drift;
            // 40 ms of latency, and up to 30 ms more.
            let late = 40_000 + tick * 7_919 % 30_000;
            let server = Tick(u32::MAX - 100).wrapping_add(tick as u32);
            clock.heard(server, here(tick * TICK_US + late));
            let Some(next) = clock.next(here(tick * TICK_US + 70_000)) else {
                jumps += 1;
                continue;
            };
            let now =
                Tick(u32::MAX - 100).wrapping_add(((tick * TICK_US + 70_000) / TICK_US) as u32);
            let behind = i64::from(now.0.wrapping_sub(next.0).cast_signed());
            worst = worst.max(behind);
            best = best.min(behind);
            jumps += usize::from(last.is_some_and(|last: Tick| last.wrapping_add(1) != next));
            last = Some(next);
        }
        (worst, best, jumps)
    }

    #[test]
    fn it_stays_behind_the_server_and_never_ahead() {
        let (worst, best, jumps) = run(0);
        assert!(best >= 0 && worst <= 4, "{best} to {worst} behind");
        assert_eq!(jumps, 0, "a regular count");
    }

    #[test]
    fn a_pause_is_as_long_in_ticks_as_it_was() {
        for pause in (TICK_US..10 * TICK_US).step_by(1_000) {
            let mut clock = TickClock::new(30, Tick(0), 0);
            let mut now = 0;
            let mut last = clock.next(now).expect("the first");
            // Two pauses with regular ticks in between.
            for step in [TICK_US, pause, TICK_US, TICK_US, pause] {
                now += step;
                clock.heard(Tick((now / TICK_US) as u32), now);
                let next = clock.next(now).expect("not ahead");
                let ticks = f64::from(next.0 - last.0);
                let off = ticks - step as f64 / TICK_US as f64;
                assert!(off.abs() <= 0.51, "{ticks} ticks for {step} us");
                last = next;
            }
        }
    }

    #[test]
    fn what_waited_for_a_game_that_loaded_does_not_put_it_ahead() {
        const LOADING_S: i64 = 120;
        let now = LOADING_S * 1_000_000;
        // The first frame comes long after `Welcome`, and reads what arrived since then.
        let mut clock = TickClock::new(30, Tick(0), now);
        for second in 0..=LOADING_S {
            clock.heard(Tick(second as u32 * 30), second * 1_000_000);
        }
        let next = clock.next(now).expect("the first");
        let ahead = i64::from(next.0) - LOADING_S * 30;
        assert!((-1..=1).contains(&ahead), "{ahead} ticks ahead");
    }

    #[test]
    fn a_clock_that_is_wrong_is_followed() {
        for drift in [-200, 200] {
            let (worst, best, jumps) = run(drift);
            assert!(
                best >= -1 && worst <= 5,
                "{drift}: {best} to {worst} behind"
            );
            assert!(jumps <= 5, "{drift}: {jumps} jumps");
        }
    }
}
