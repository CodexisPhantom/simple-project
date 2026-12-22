//! Which frames of the game simulate a tick.

use sixm_telemetry::MonotonicUs;

/// Picks the frames that simulate a tick: a game has another rate, and one that changes.
#[derive(Debug)]
pub(crate) struct Pace {
    tick_us: i64,
    /// When the next tick is due. `None` before the first.
    due_us: Option<i64>,
}

impl Pace {
    pub fn new(tick_hz: u16) -> Self {
        Self {
            tick_us: 1_000_000 / i64::from(tick_hz.max(1)),
            due_us: None,
        }
    }

    /// Whether the frame at `now` simulates a tick.
    pub fn is_due(&mut self, now: MonotonicUs) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_keep_their_rate_at_any_frame_rate() {
        for (fps, expected) in [(30, 300), (45, 300), (60, 300), (144, 300), (20, 200)] {
            let mut pace = Pace::new(30);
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
