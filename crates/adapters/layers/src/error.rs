//! The one error type of `sixm-layers`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by profile parsing, folder resolution and fingerprint scoring.
#[derive(Debug, Error)]
pub enum Error {
    /// A profile file is not valid TOML or does not match the strict schema.
    #[error("invalid layer profile `{profile}`: {source}")]
    ProfileParse {
        /// Profile name (`larp`, `larp-amd`, `revictory` or `victory`).
        profile: String,
        /// The TOML parser error.
        #[source]
        source: toml::de::Error,
    },
    /// A profile parsed as TOML but failed a semantic check.
    #[error("invalid layer profile `{profile}`: {message}")]
    ProfileInvalid {
        /// Profile name.
        profile: String,
        /// What is wrong with the value.
        message: String,
    },
    /// A layer id string is not one of the four known profiles.
    #[error("unknown layer id `{0}`")]
    UnknownLayerId(String),
    /// A profile has no executable candidate.
    #[error("profile `{profile}` has no executable candidate at `{path}`")]
    ExecutableNotFound {
        /// Profile name.
        profile: &'static str,
        /// The candidate checked.
        path: PathBuf,
    },
    /// The injected environment has no per-user application data folder.
    #[error("profile `{profile}` needs `local_appdata`, but the injected environment has none")]
    MissingLocalAppData {
        /// Profile name.
        profile: &'static str,
    },
    /// A profile declares no install folder.
    #[error("profile `{profile}` has no install folder")]
    MissingInstallFolder {
        /// Profile name.
        profile: &'static str,
    },
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The result type used by `sixm-layers`.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors from folder resolution; they are part of [`enum@Error`].
pub type LocateError = Error;

/// Errors from fingerprint scoring; they are part of [`enum@Error`].
pub type DetectError = Error;
