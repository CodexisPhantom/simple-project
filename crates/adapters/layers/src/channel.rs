//! The update channels.

use serde::{Deserialize, Serialize};

/// Which releases a user receives. Only an explicit setting changes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Releases everyone gets.
    #[default]
    Stable,
    /// Releases under test.
    Beta,
}
