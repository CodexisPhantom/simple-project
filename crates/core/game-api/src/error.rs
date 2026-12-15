//! The one error type of `sixm-game-api`.
//!
//! Every fallible trait method returns [`Result`], which carries the
//! game-agnostic failure kinds core crates can match on. An adapter maps its
//! own native-layer failures into this enum so the core never sees a native id
//! or an adapter type (layering rule 2).

use std::fmt;

use crate::entity::EntityHandle;

/// Errors returned by fallible `sixm-game-api` operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The current build cannot serve this call: the named native or capability
    /// slot is absent or still unmeasured (game-adapter.md §11, §14.1).
    ///
    /// `native` is always the name, never an id.
    NotInBuild {
        /// The native or capability slot name, as it appears in build data.
        native: &'static str,
    },
    /// The call needs the elected game script thread and was made elsewhere
    /// (game-adapter.md §9).
    NotOnScriptThread,
    /// An argument was outside the range the operation accepts.
    InvalidArgument {
        /// The argument name.
        name: &'static str,
    },
    /// The handle does not resolve to a live entity.
    UnknownEntity {
        /// The handle that did not resolve.
        handle: EntityHandle,
    },
    /// The underlying game or host cannot provide the operation right now.
    Unavailable {
        /// The operation name.
        operation: &'static str,
    },
}

/// The result type used by fallible `sixm-game-api` operations.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInBuild { native } => {
                write!(f, "{native} is not available in this game build")
            }
            Self::NotOnScriptThread => {
                write!(f, "call is not on the elected game script thread")
            }
            Self::InvalidArgument { name } => write!(f, "invalid argument: {name}"),
            Self::UnknownEntity { handle } => write!(f, "unknown entity handle: {handle:?}"),
            Self::Unavailable { operation } => write!(f, "{operation} is unavailable"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn not_in_build_error_names_the_slot() {
        let error = Error::NotInBuild {
            native: "set_weather",
        };
        assert!(error.to_string().contains("set_weather"));
    }
}
