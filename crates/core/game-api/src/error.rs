//! The one error type of `sixm-game-api`.

use thiserror::Error;

use crate::entity::EntityHandle;

/// Errors returned by fallible `sixm-game-api` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// The current build cannot serve the named native or capability slot.
    #[error("not in build: {native}")]
    NotInBuild {
        /// The native name or capability slot, never a native id.
        native: &'static str,
    },
    /// The handle does not name an entity the world knows.
    #[error("unknown entity handle: {0:?}")]
    UnknownEntity(EntityHandle),
    /// An argument is outside the range the game accepts.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
}

/// The result type used by fallible `sixm-game-api` operations.
pub type Result<T> = std::result::Result<T, Error>;
