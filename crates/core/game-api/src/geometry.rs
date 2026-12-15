//! Plain spatial values exchanged by the game API.
//!
//! Positions and directions are in metres in the game world; headings are in
//! radians around the vertical axis. The sizes are part of the contract:
//! [`Vec3`] is 12 bytes and [`Heading`] is 4 bytes, so `PlayerState` totals
//! 64 bytes (game-adapter.md §3).

/// A position or direction in world space, in metres.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    /// X component in metres.
    pub x: f32,
    /// Y component in metres.
    pub y: f32,
    /// Z component in metres.
    pub z: f32,
}

impl Vec3 {
    /// The zero vector.
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    /// Creates a vector from its components.
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

/// A heading around the vertical axis, in radians.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Heading(pub f32);

impl Heading {
    /// Creates a heading from radians.
    pub const fn new(radians: f32) -> Self {
        Self(radians)
    }

    /// The heading in radians.
    pub const fn radians(self) -> f32 {
        self.0
    }
}
