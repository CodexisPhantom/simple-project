//! The one error type of `sixm-security`.

use thiserror::Error;

use crate::rate::BucketKey;

/// Errors returned by fallible `sixm-security` operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// A token bucket had no permit left for the key.
    #[error("rate limit exceeded for {key:?}; retry after {retry_after_us} us")]
    RateLimited {
        /// The bucket that refused the take.
        key: BucketKey,
        /// Microseconds until one permit is available again; `i64::MAX` when
        /// the policy never refills.
        retry_after_us: i64,
    },
}

/// The result type used by fallible `sixm-security` operations.
pub type Result<T> = std::result::Result<T, Error>;
