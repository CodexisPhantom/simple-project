//! The one error type of `sixm-common`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by fallible `sixm-common` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A config file does not exist.
    #[error("config file not found: {}", path.display())]
    ConfigNotFound {
        /// The path passed to config loading.
        path: PathBuf,
    },
    /// A config file exists but could not be read.
    #[error("failed to read config {}: {source}", path.display())]
    ConfigRead {
        /// The path passed to config loading.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A config file is not valid TOML or not a valid config.
    #[error("invalid config {} at line {line}, column {column}: {source}", path.display())]
    ConfigParse {
        /// The path the text was read from.
        path: PathBuf,
        /// One-based line of the TOML error.
        line: usize,
        /// One-based column of the TOML error.
        column: usize,
        /// The TOML deserialization error.
        #[source]
        source: Box<toml::de::Error>,
    },
    /// A typed config section could not be deserialized.
    #[error("invalid config section [{section}] in {}: {source}", path.display())]
    ConfigSection {
        /// The path the text was read from.
        path: PathBuf,
        /// The section name requested.
        section: String,
        /// The TOML deserialization error for the section.
        #[source]
        source: Box<toml::de::Error>,
    },
}

/// The result type used by fallible `sixm-common` operations.
pub type Result<T> = std::result::Result<T, Error>;
