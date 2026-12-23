//! The single error type of the M1 host spike.

use thiserror::Error;

/// Errors returned by `sixm-host` startup, status and crash-handling setup.
#[derive(Debug, Error)]
pub enum Error {
    /// A Win32 call failed and returned the given error code.
    #[error("{operation} failed with Win32 error {code}")]
    Windows {
        /// The API whose failure is reported.
        operation: &'static str,
        /// The Win32 error code from `GetLastError`.
        code: u32,
    },
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Serializing or parsing the client status file failed.
    #[error("status json error: {0}")]
    Json(#[from] serde_json::Error),
    /// A `retour` detour operation failed.
    #[cfg(windows)]
    #[error("detour error: {0}")]
    Detour(#[from] retour::Error),
    /// The game has shown no new frame for some time.
    #[error("the carrier of the tick is silent")]
    CarrierSilent,
    /// The function has a detour already.
    #[error("the function has a detour already")]
    AlreadyDetoured,
    /// The detour is not installed.
    #[error("the detour is not installed")]
    NotDetoured,
    /// `sixm-telemetry` or `sixm-common` returned an error.
    #[error("telemetry error: {0}")]
    Telemetry(#[from] sixm_telemetry::Error),
    /// `sixm-gta6` image, identity, build data or scan returned an error.
    #[error("game adapter error: {0}")]
    Gta6(#[from] sixm_gta6::Error),
    /// No game image candidate appeared before the retry budget ended.
    #[error("game image not found after {attempts} attempts")]
    ImageNotFound {
        /// Number of attempts made.
        attempts: u32,
    },
    /// Crash handling is already armed in this process.
    #[error("crash handling is already armed")]
    AlreadyArmed,
    /// A required feature is not available in this process.
    #[error("{0}")]
    Unavailable(&'static str),
}

/// The result type used by `sixm-host`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build a [`Error::Windows`] from the calling thread's last Win32 error.
#[cfg(windows)]
pub(crate) fn last_error(operation: &'static str) -> Error {
    Error::Windows {
        operation,
        code: crate::ffi::last_error_code(),
    }
}
