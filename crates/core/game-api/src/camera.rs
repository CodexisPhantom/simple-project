//! The `Camera` trait.

use crate::{Result, Vec3};

/// Where the local view looks.
pub trait Camera: Send + Sync {
    /// The camera's world-space position.
    fn position(&self) -> Result<Vec3>;
    /// The camera's forward direction.
    fn forward(&self) -> Result<Vec3>;
}
