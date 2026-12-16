//! The `Input` trait and the keyboard and mouse events it delivers.

use crate::Result;

/// A key as the game sees it, as a 16-bit key code.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Key(pub u16);

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The left button.
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
    /// The back button.
    Back,
    /// The forward button.
    Forward,
}

/// One keyboard or mouse event, in the order the game saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// A key was pressed.
    KeyDown(Key),
    /// A key was released.
    KeyUp(Key),
    /// A mouse button was pressed.
    MouseButtonDown(MouseButton),
    /// A mouse button was released.
    MouseButtonUp(MouseButton),
    /// The mouse moved by `(dx, dy)`.
    MouseMove {
        /// Horizontal movement.
        dx: i32,
        /// Vertical movement.
        dy: i32,
    },
    /// The mouse wheel moved by `delta`.
    MouseWheel {
        /// Wheel movement in notches.
        delta: i32,
    },
}

/// Keyboard and mouse as the game sees them.
pub trait Input: Send + Sync {
    /// Takes keyboard and mouse input away from the game.
    fn capture(&self) -> Result<()>;
    /// Gives keyboard and mouse input back to the game.
    fn release(&self) -> Result<()>;
    /// Whether input is currently captured.
    fn captured(&self) -> bool;
    /// Appends at most `out.capacity() - out.len()` pending events to `out`,
    /// without clearing its existing contents or reallocating, and returns the
    /// number appended.
    fn drain(&self, out: &mut Vec<InputEvent>) -> usize;
}
