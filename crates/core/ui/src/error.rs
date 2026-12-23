//! The one error type of `sixm-ui`.

use thiserror::Error;

/// Errors returned by fallible `sixm-ui` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// A resource name is not a DNS host label allowed as a page origin.
    #[error(
        "invalid resource name `{0}`: must be a DNS host label ([a-z0-9-]{{1,63}}, no leading or trailing '-', not 'app')"
    )]
    InvalidResourceName(String),
    /// A callback name does not match `[A-Za-z0-9_.-]{1,64}`.
    #[error("invalid callback name `{0}`: must match [A-Za-z0-9_.-]{{1,64}}")]
    InvalidCallbackName(String),
    /// A UI configuration value is outside its supported range.
    #[error("invalid UI configuration: {0}")]
    InvalidConfig(String),
    /// What draws the pages cannot do what it is told.
    #[error("{0}")]
    Backend(String),
    /// The shared `sixm-common` config loader failed.
    #[error("config load failed: {0}")]
    Config(#[from] sixm_common::Error),
}

/// The result type used by fallible `sixm-ui` operations.
pub type Result<T> = std::result::Result<T, Error>;
