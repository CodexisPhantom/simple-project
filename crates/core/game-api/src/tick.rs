//! The `Tick` trait and the game frame identifier.

/// The game's own frame counter value.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameId(pub u64);

/// The game's own frame counter and script thread.
pub trait Tick: Send + Sync {
    /// The game's frame counter, which advances once per game frame.
    fn frame(&self) -> u64;
    /// The elected script thread id, or zero before election.
    fn thread(&self) -> i64;
    /// Whether a script thread is currently elected.
    fn elected(&self) -> bool;
}
