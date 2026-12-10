//! The one error type of `sixm-telemetry`.
//!
//! Hand-written `Display` / `std::error::Error` / `From` impls reproduce the
//! M0-003 template shape without adding a dependency: this skeleton declares
//! none, and `thiserror` is not in `[workspace.dependencies]` yet. Switching to
//! `#[derive(Error)]` when M0-003 lands is a mechanical change in this file.

use std::fmt;

/// Errors returned by fallible `sixm-telemetry` operations.
#[derive(Debug)]
pub enum Error {
    /// An underlying I/O operation failed. Writers added by the later M0
    /// issues (crash record, position log) report failures through this
    /// variant instead of failing the host process.
    Io(std::io::Error),
}

/// The result type used by fallible `sixm-telemetry` operations.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(source) => write!(f, "io error: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) => Some(source),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(source: std::io::Error) -> Self {
        Self::Io(source)
    }
}
