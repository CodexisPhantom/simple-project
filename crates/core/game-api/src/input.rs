//! Keyboard and mouse as the game sees them.
//!
//! The input hook owns the platform key mapping; the core crate only transports
//! opaque key codes and pointer events through [`Input`].

use crate::error::Result;

/// A keyboard key, identified by an opaque key code assigned by the input hook.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub u16);

/// A mouse button.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// Left button.
    Left,
    /// Right button.
    Right,
    /// Middle button.
    Middle,
    /// Back side button.
    Back,
    /// Forward side button.
    Forward,
}

/// One keyboard or mouse event captured by the input hook.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    /// A key was pressed.
    KeyDown(Key),
    /// A key was released.
    KeyUp(Key),
    /// A mouse button was pressed.
    MouseDown(MouseButton),
    /// A mouse button was released.
    MouseUp(MouseButton),
    /// The pointer moved to window client coordinates in pixels.
    MouseMove {
        /// X coordinate in client pixels.
        x: f32,
        /// Y coordinate in client pixels.
        y: f32,
    },
    /// The wheel scrolled by a number of notches.
    MouseWheel {
        /// Wheel delta in notches; positive is away from the user.
        delta: f32,
    },
}

/// Keyboard and mouse capture plus the captured event queue.
pub trait Input: Send + Sync {
    /// Captures keyboard and mouse for the UI.
    fn capture(&self) -> Result<()>;
    /// Releases capture back to the game.
    fn release(&self) -> Result<()>;
    /// Whether input is currently captured.
    fn captured(&self) -> bool;
    /// Appends queued events to `out` and returns how many were copied.
    fn drain(&self, out: &mut Vec<InputEvent>) -> usize;
}
