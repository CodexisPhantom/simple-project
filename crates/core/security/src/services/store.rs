//! What a launcher keeps of a session from one run to the next.

use std::{fmt, io};

use zeroize::Zeroizing;

/// The part of a session that outlives the launcher.
#[derive(Clone, PartialEq, Eq)]
pub struct Kept {
    /// The address the player logged in with, to show it.
    pub email: String,
    /// Gets the next pair of tokens, once.
    pub refresh_token: Zeroizing<String>,
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kept").finish_non_exhaustive()
    }
}

/// Where the operating system keeps secrets for one user.
pub trait TokenStore: Send + Sync {
    /// What is there, if anything.
    fn load(&self) -> io::Result<Option<Kept>>;
    /// Puts `kept` in the place of what was there.
    fn save(&self, kept: &Kept) -> io::Result<()>;
    /// Leaves nothing.
    fn clear(&self) -> io::Result<()>;
}
