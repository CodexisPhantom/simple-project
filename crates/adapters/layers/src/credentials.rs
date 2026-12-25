//! The refresh token of a player, where the system keeps secrets (services.md §3).
//!
//! That is the credential store of Windows, and on Linux the Secret Service or else a file that
//! only the user can read (M10-009). Only programs of the same user get it from there, and it does
//! not go to other computers. Where nothing can keep it safely, and on macOS, which is only for
//! development, the player logs in again after each start.

use std::io;

use sixm_security::services::{Kept, TokenStore};

use crate::platform;

/// The store of the operating system.
#[derive(Debug)]
pub struct SystemStore {
    name: String,
}

impl SystemStore {
    /// The place for the session at the services with this address. Other services have another one:
    /// a token must not go to them.
    pub fn new(base_url: &str) -> Self {
        Self {
            name: format!("SixM {base_url}"),
        }
    }
}

impl TokenStore for SystemStore {
    fn load(&self) -> io::Result<Option<Kept>> {
        let found = platform::read_credential(&self.name)?;
        Ok(found.map(|(email, refresh_token)| Kept {
            email,
            refresh_token,
        }))
    }

    fn save(&self, kept: &Kept) -> io::Result<()> {
        platform::write_credential(&self.name, &kept.email, &kept.refresh_token)
    }

    fn clear(&self) -> io::Result<()> {
        platform::delete_credential(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In the real store of whoever runs the test, below an address that nobody has.
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn a_token_is_there_until_it_is_cleared() {
        let services =
            |name| SystemStore::new(&format!("https://{name}-{}.invalid", std::process::id()));
        let (store, other) = (services("one"), services("other"));
        assert_eq!(store.load().expect("readable"), None);
        for token in ["first", "a second one that is longer"] {
            let kept = Kept {
                email: "ana.ção@example.test".to_owned(),
                refresh_token: token.to_owned().into(),
            };
            store.save(&kept).expect("saved");
            assert_eq!(store.load().expect("readable"), Some(kept));
        }
        assert_eq!(other.load().expect("readable"), None);
        store.clear().expect("cleared");
        assert_eq!(store.load().expect("readable"), None);
        store.clear().expect("nothing to do");
    }

    #[test]
    #[cfg(not(any(windows, target_os = "linux")))]
    fn without_a_store_nothing_is_kept() {
        let store = SystemStore::new("https://services.example.test");
        let kept = Kept {
            email: "ana@example.test".to_owned(),
            refresh_token: "token".to_owned().into(),
        };
        let error = store.save(&kept).expect_err("no store");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(store.load().expect("nothing"), None);
        store.clear().expect("nothing to do");
    }
}
