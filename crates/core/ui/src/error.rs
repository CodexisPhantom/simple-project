//! The one error type of `sixm-ui`.

/// Errors returned by fallible `sixm-ui` operations.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A resource name failed validation.
    #[error(
        "invalid resource name `{0}`: must be a DNS host label ([a-z0-9-]{{1,63}}, no leading or trailing '-', not 'app')"
    )]
    InvalidResourceName(String),
    /// A callback name failed validation.
    #[error("invalid callback name `{0}`: must match [A-Za-z0-9_.-]{{1,64}}")]
    InvalidCallbackName(String),
    /// A UI configuration value is out of range.
    #[error("invalid UI configuration: {0}")]
    InvalidConfig(String),
    /// The UI backend reported a failure.
    #[error("ui backend error: {0}")]
    Backend(String),
}

/// The result type used by fallible `sixm-ui` operations.
pub type Result<T> = std::result::Result<T, Error>;
