//! The one error type of `sixm-game-api`.

use thiserror::Error;

use crate::entity::EntityHandle;

/// Errors returned by fallible `sixm-game-api` operations.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The current build cannot serve the named native or capability slot.
    #[error("not in build: {native}")]
    NotInBuild {
        /// The native name or capability slot, never a native id.
        native: &'static str,
    },
    /// A capability or value is not available yet, such as the local player
    /// before the game has created it.
    #[error("not ready: {0}")]
    NotReady(&'static str),
    /// The handle does not name an entity the world knows.
    #[error("unknown entity handle: {0:?}")]
    UnknownEntity(EntityHandle),
    /// An argument is outside the range the game accepts.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
}

/// The result type used by fallible `sixm-game-api` operations.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::Error;
    use crate::EntityHandle;

    #[test]
    fn not_in_build_display_names_the_missing_native() {
        let error = Error::NotInBuild {
            native: "SET_WEATHER",
        };
        assert_eq!(error.to_string(), "not in build: SET_WEATHER");
    }

    #[test]
    fn not_ready_display_names_what_is_unavailable() {
        let error = Error::NotReady("local player");
        assert_eq!(error.to_string(), "not ready: local player");
    }

    #[test]
    fn unknown_entity_display_includes_the_handle() {
        let error = Error::UnknownEntity(EntityHandle { a: 1, b: 2 });
        assert_eq!(
            error.to_string(),
            "unknown entity handle: EntityHandle { a: 1, b: 2 }"
        );
    }

    #[test]
    fn invalid_argument_display_names_the_argument() {
        let error = Error::InvalidArgument("weather index out of range");
        assert_eq!(
            error.to_string(),
            "invalid argument: weather index out of range"
        );
    }
}
