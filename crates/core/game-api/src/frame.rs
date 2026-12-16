//! The `Frame` trait: a presented frame, which is not a tick.

use std::time::Duration;

/// A presented frame, which is not a tick.
pub trait Frame: Send + Sync {
    /// How many frames have been presented.
    fn presented(&self) -> u64;
    /// How much of the frame's budget remains.
    fn budget_left(&self) -> Duration;
}
