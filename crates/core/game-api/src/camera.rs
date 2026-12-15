//! Where the local view looks.

use crate::error::Result;
use crate::geometry::Vec3;

/// The game camera.
pub trait Camera: Send + Sync {
    /// The camera's world position.
    fn position(&self) -> Result<Vec3>;
    /// The camera's forward direction.
    fn forward(&self) -> Result<Vec3>;
}
