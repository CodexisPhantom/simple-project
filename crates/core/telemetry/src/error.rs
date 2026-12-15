//! The one error type of `sixm-telemetry`.

use thiserror::Error;

/// Errors returned by fallible `sixm-telemetry` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed. Writers added by the later M0
    /// issues (crash record, position log) report failures through this
    /// variant instead of failing the host process.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A metric name was registered a second time in the same [`crate::metrics::Registry`].
    #[error("metric already registered: {0}")]
    DuplicateMetric(&'static str),
    /// A histogram was registered with unsorted bounds or more than the
    /// supported number of finite buckets.
    #[error("invalid histogram bounds: {0}")]
    InvalidMetricBounds(&'static str),
}

/// The result type used by fallible `sixm-telemetry` operations.
pub type Result<T> = std::result::Result<T, Error>;
