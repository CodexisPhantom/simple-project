//! The game's own frame counter and script thread.

/// A monotonic frame identifier from the game's frame counter.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FrameId(pub u64);

/// The game's frame counter and elected script thread.
///
/// Kept separate from [`crate::Frame`]: with frame generation on, `Present`
/// runs several times per tick (ADR-0019).
pub trait Tick: Send + Sync {
    /// The game's frame counter.
    fn frame(&self) -> u64;
    /// The elected script thread id.
    fn thread(&self) -> i64;
    /// Whether the carrier currently has an elected script thread.
    fn elected(&self) -> bool;
}
