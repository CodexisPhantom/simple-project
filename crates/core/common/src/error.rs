//! The one error type of `sixm-common`.
//!
//! One `Error` enum and one `Result<T>` alias per crate (architecture.md,
//! "Conventions inside every crate"). Libraries use `thiserror`; `anyhow`
//! stays in apps and `xtask` only.

use thiserror::Error;

/// Errors returned by fallible `sixm-common` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed. The config-loading and logging-setup
    /// code added by later M0 issues reports failures through this variant
    /// instead of panicking or leaking `anyhow::Error`.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The result type used by fallible `sixm-common` operations.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn io_converts_and_displays() {
        let err = Error::from(std::io::Error::other("boom"));
        assert_eq!(err.to_string(), "io error: boom");
    }

    #[test]
    fn io_source_is_the_io_error() {
        let err = Error::from(std::io::Error::other("boom"));
        let source = std::error::Error::source(&err).expect("io error has a source");
        assert!(source.to_string().contains("boom"), "{source:?}");
    }
}
