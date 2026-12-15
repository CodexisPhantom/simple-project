//! The one error type of `sixm-telemetry`.

use thiserror::Error;

/// Errors returned by fallible `sixm-telemetry` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The result type used by fallible `sixm-telemetry` operations.
pub type Result<T> = std::result::Result<T, Error>;
