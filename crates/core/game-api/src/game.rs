//! The `Game` trait: the entry point to everything else.

use crate::{Camera, Frame, Input, Player, Result, Tick, World};

/// The running game: entry to everything else.
pub trait Game: Send + Sync {
    /// The world around the local player.
    fn world(&self) -> &dyn World;
    /// The local player; returns [`crate::Error::NotReady`] when no player is available yet.
    fn player(&self) -> Result<&dyn Player>;
    /// Keyboard and mouse as the game sees them.
    fn input(&self) -> &dyn Input;
    /// Where the local view looks.
    fn camera(&self) -> &dyn Camera;
    /// The game's own frame counter and script thread.
    fn tick(&self) -> &dyn Tick;
    /// A presented frame, which is not a tick.
    fn frame(&self) -> &dyn Frame;
}
