//! What a script is told when the store of its resource says no (scripting.md §10.7). The store itself
//! is in `sixm-resources`, and the program around the host has it.

use sixm_resources::KvpError;

use crate::generated::types::{ErrorKind, HostError};

impl From<KvpError> for HostError {
    fn from(error: KvpError) -> Self {
        let kind = match &error {
            KvpError::LongKey(_) | KvpError::LongValue(_) => ErrorKind::InvalidArgument,
            KvpError::TooManyKeys(_) | KvpError::ResourceFull(_) | KvpError::ServerFull(_) => {
                ErrorKind::BudgetExceeded
            }
            KvpError::TooFast(_) => ErrorKind::RateLimited,
            KvpError::Damaged(_) | KvpError::Io { .. } | KvpError::Lost(_) => {
                ErrorKind::StorageFailed
            }
        };
        if kind == ErrorKind::StorageFailed {
            tracing::error!(%error, "a resource cannot reach what it keeps");
        }
        Self::new(kind, error.to_string())
    }
}
