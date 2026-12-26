//! Convars: the named strings an operator sets and scripts read (scripting.md §10.6).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sixm_proto::limits::{MAX_REPLICATED_CONVAR_BYTES, MAX_REPLICATED_CONVARS};
use thiserror::Error;

/// Longest convar name in bytes.
pub const MAX_CONVAR_NAME_BYTES: usize = 64;
/// Longest convar value in bytes.
pub const MAX_CONVAR_VALUE_BYTES: usize = 4 * 1024;
/// Convars a server holds. A script with `convar.write` can create some, so there is an end.
pub const MAX_CONVARS: usize = 4 * 1024;

/// A name ending in this is secret without being listed.
const SECRET_SUFFIX: &str = "_secret";

/// Why a convar was not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ConvarError {
    /// The name is empty, too long, or has a character other than `[A-Za-z0-9_.:-]`.
    #[error("a convar name is 1 to {MAX_CONVAR_NAME_BYTES} characters of [A-Za-z0-9_.:-]")]
    Name,
    /// The value is too long, or has a line break or another control character.
    #[error("a convar value is one line of at most {MAX_CONVAR_VALUE_BYTES} bytes")]
    Value,
    /// A replicated value goes to every player, so it is shorter than others.
    #[error("a replicated convar value is at most {MAX_REPLICATED_CONVAR_BYTES} bytes")]
    ReplicatedValue,
    /// There are [`MAX_REPLICATED_CONVARS`] replicated ones already.
    #[error("there are {MAX_REPLICATED_CONVARS} replicated convars already")]
    TooManyReplicated,
    /// There are [`MAX_CONVARS`] already.
    #[error("there are {MAX_CONVARS} convars already")]
    TooMany,
}

#[derive(Clone)]
struct Convar {
    value: String,
    replicated: bool,
    /// The resource that wrote it, `None` for the operator.
    author: Option<String>,
}

/// Every convar of the server.
///
/// Its `Debug` output has the names only: a value may be a password.
#[derive(Clone, Default)]
pub struct ConvarSet {
    values: BTreeMap<String, Convar>,
    secrets: BTreeSet<String>,
}

impl ConvarSet {
    /// Writes a convar. `replicated` makes clients see it, unless it is secret; without it, one
    /// that was replicated no longer is. `author` is the resource that writes, `None` for the
    /// operator.
    pub fn set(
        &mut self,
        name: &str,
        value: &str,
        replicated: bool,
        author: Option<&str>,
    ) -> Result<(), ConvarError> {
        check_name(name)?;
        if value.len() > MAX_CONVAR_VALUE_BYTES || value.contains(char::is_control) {
            return Err(ConvarError::Value);
        }
        if self.values.len() >= MAX_CONVARS && !self.values.contains_key(name) {
            return Err(ConvarError::TooMany);
        }
        if replicated && !self.is_secret(name) {
            if value.len() > MAX_REPLICATED_CONVAR_BYTES {
                return Err(ConvarError::ReplicatedValue);
            }
            if !self.is_replicated(name) && self.replicated().count() >= MAX_REPLICATED_CONVARS {
                return Err(ConvarError::TooManyReplicated);
            }
        }
        let convar = Convar {
            value: value.to_owned(),
            replicated,
            author: author.map(str::to_owned),
        };
        self.values.insert(name.to_owned(), convar);
        Ok(())
    }

    /// Takes a convar away: a client does that when the server stops replicating one.
    pub fn remove(&mut self, name: &str) {
        self.values.remove(name);
    }

    /// Makes a convar secret, whether it is set already or later.
    pub fn mark_secret(&mut self, name: &str) -> Result<(), ConvarError> {
        check_name(name)?;
        self.secrets.insert(name.to_owned());
        Ok(())
    }

    /// The value of a convar, secret or not. Scripts read through `sixm-scripting::convar`, which
    /// knows what they may see.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|convar| convar.value.as_str())
    }

    /// Whether the value must stay on the server.
    pub fn is_secret(&self, name: &str) -> bool {
        name.ends_with(SECRET_SUFFIX) || self.secrets.contains(name)
    }

    /// Whether clients get the convar.
    pub fn is_replicated(&self, name: &str) -> bool {
        !self.is_secret(name)
            && self
                .values
                .get(name)
                .is_some_and(|convar| convar.replicated)
    }

    /// The resource that wrote the convar last, `None` for the operator.
    pub fn author(&self, name: &str) -> Option<&str> {
        self.values.get(name)?.author.as_deref()
    }

    /// What clients get, by name.
    pub fn replicated(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .filter(|(name, _)| self.is_replicated(name))
            .map(|(name, convar)| (name.as_str(), convar.value.as_str()))
    }

    /// How many convars are set.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether none is set.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl fmt::Debug for ConvarSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConvarSet")
            .field("names", &self.values.keys())
            .field("secrets", &self.secrets)
            .finish()
    }
}

fn check_name(name: &str) -> Result<(), ConvarError> {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte);
    if (1..=MAX_CONVAR_NAME_BYTES).contains(&name.len()) && name.bytes().all(allowed) {
        Ok(())
    } else {
        Err(ConvarError::Name)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConvarError, ConvarSet, MAX_CONVARS, MAX_REPLICATED_CONVAR_BYTES, MAX_REPLICATED_CONVARS,
    };

    #[test]
    fn a_secret_is_never_replicated() {
        let mut convars = ConvarSet::default();
        for name in ["motd", "db_secret", "db_password"] {
            convars.set(name, "x", true, None).expect("valid");
        }
        convars.mark_secret("db_password").expect("valid");
        assert_eq!(convars.replicated().collect::<Vec<_>>(), [("motd", "x")]);
        assert_eq!(convars.get("db_password"), Some("x"));

        convars.set("motd", "y", false, None).expect("valid");
        assert_eq!(convars.replicated().count(), 0, "set takes it back");
    }

    #[test]
    fn what_goes_to_clients_is_bounded() {
        let mut convars = ConvarSet::default();
        let long = "v".repeat(MAX_REPLICATED_CONVAR_BYTES + 1);
        let refused = convars.set("a", &long, true, None);
        assert_eq!(refused, Err(ConvarError::ReplicatedValue));
        convars.set("a", &long, false, None).expect("stays here");
        convars
            .set("a_secret", &long, true, None)
            .expect("stays here");

        for index in 0..MAX_REPLICATED_CONVARS {
            let name = format!("n{index}");
            convars.set(&name, "", true, None).expect("room");
        }
        let one_more = convars.set("one_more", "", true, None);
        assert_eq!(one_more, Err(ConvarError::TooManyReplicated));
        convars.set("n7", "again", true, None).expect("not new");
        convars.remove("n7");
        convars.set("one_more", "", true, None).expect("room again");
    }

    #[test]
    fn debug_output_has_no_value() {
        let mut convars = ConvarSet::default();
        convars.set("token", "hunter2", false, None).expect("valid");
        let printed = format!("{convars:?}");
        assert!(printed.contains("token") && !printed.contains("hunter2"));
    }

    #[test]
    fn names_values_and_their_number_are_bounded() {
        let mut convars = ConvarSet::default();
        for name in ["", "a b", "caf\u{e9}", &"n".repeat(65)] {
            assert_eq!(convars.set(name, "", false, None), Err(ConvarError::Name));
        }
        for value in ["two\nlines", &"v".repeat(4_097)] {
            assert_eq!(
                convars.set("a", value, false, None),
                Err(ConvarError::Value)
            );
        }
        for index in 0..MAX_CONVARS {
            let name = format!("n{index}");
            convars.set(&name, "", false, None).expect("room");
        }
        let one_more = convars.set("one_more", "", false, None);
        assert_eq!(one_more, Err(ConvarError::TooMany));
        convars.set("n7", "again", false, None).expect("not new");
    }
}
