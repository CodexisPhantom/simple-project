//! Positions, directions and headings.

/// A position or direction in world space, in metres.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    /// The x coordinate, in metres.
    pub x: f32,
    /// The y coordinate, in metres.
    pub y: f32,
    /// The z coordinate, in metres.
    pub z: f32,
}

/// A yaw heading in degrees, matching the game's own heading values.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Heading(pub f32);
