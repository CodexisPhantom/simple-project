//! The one error type of `sixm-world`.

use sixm_common::EntityId;
use thiserror::Error;

/// Errors returned by fallible `sixm-world` operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// The world already holds the maximum number of live entities.
    #[error("world is at the {capacity}-entity cap")]
    Capacity {
        /// Hard cap on live entities ([`crate::MAX_ENTITIES`]).
        capacity: usize,
    },
    /// The 20-bit entity index space is exhausted by live and retired slots.
    #[error("entity index space is exhausted")]
    IndexSpaceExhausted,
    /// The handle names no live entity: it was never spawned, was despawned, or is stale.
    #[error("entity {entity:?} does not exist or its generation is stale")]
    NoSuchEntity {
        /// The handle that failed to resolve.
        entity: EntityId,
    },
    /// A number was NaN or infinite, so it names no place in the world.
    #[error("{field} is not finite")]
    NotFinite {
        /// The offending field.
        field: &'static str,
    },
}

/// The result type used by fallible `sixm-world` operations.
pub type Result<T> = std::result::Result<T, Error>;
