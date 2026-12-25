//! The one error type of `sixm-ui-cef`.

use std::path::PathBuf;

use thiserror::Error;

use crate::install::Refusal;

/// What keeps CEF from running.
#[derive(Debug, Error)]
pub enum Error {
    /// The browser bundle is not there, has another version or has a changed file.
    #[error("the browser bundle cannot be used: {0}")]
    Install(Refusal),
    /// A path cannot be used.
    #[error("cannot use {path}: {source}")]
    Path {
        /// The path.
        path: PathBuf,
        /// Why not.
        source: std::io::Error,
    },
}

/// The result type used by fallible `sixm-ui-cef` operations.
pub type Result<T> = std::result::Result<T, Error>;
