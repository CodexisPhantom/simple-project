//! A presented frame, which is not a tick.

use std::time::Duration;

/// A presented frame (game-adapter.md §11).
///
/// With frame generation on, `Present` runs two to four times per tick
/// (ADR-0019), so UI and profiler code must count presented frames here rather
/// than ticks.
pub trait Frame: Send + Sync {
    /// The number of frames presented so far.
    fn presented(&self) -> u64;
    /// The budget left in this presented frame.
    fn budget_left(&self) -> Duration;
}
