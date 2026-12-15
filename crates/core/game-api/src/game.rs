//! The running game and the entry points to everything else.

use crate::camera::Camera;
use crate::error::Result;
use crate::frame::Frame;
use crate::input::Input;
use crate::player::Player;
use crate::tick::Tick;
use crate::world::World;

/// The running game: entry to the world, player, input, camera, tick and frame.
pub trait Game: Send + Sync {
    /// The world around the local player.
    fn world(&self) -> &dyn World;
    /// The local player.
    fn player(&self) -> Result<&dyn Player>;
    /// Keyboard and mouse capture and events.
    fn input(&self) -> &dyn Input;
    /// The game camera.
    fn camera(&self) -> &dyn Camera;
    /// The game's frame counter and elected script thread.
    fn tick(&self) -> &dyn Tick;
    /// Presented frames.
    fn frame(&self) -> &dyn Frame;
}
