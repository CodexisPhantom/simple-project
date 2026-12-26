//! Which player may do what: the access control entries of `server.toml` (scripting.md §10.8,
//! ADR-0033).
//!
//! A [`Capability`](crate::Capability) is about a resource. An entry is about a player, and a
//! restricted command needs both.

use std::collections::BTreeSet;
use std::str::FromStr;

use thiserror::Error;

/// Who an entry is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Principal {
    /// `identifier:<type>:<value>`: one player.
    Identifier {
        /// `account` or `dev`.
        kind: String,
        /// The account id or developer name.
        value: String,
    },
    /// `group.<name>`: whoever is a member.
    Group(String),
}

impl Principal {
    const ACCOUNT: &str = "account";
    const DEV: &str = "dev";

    /// The player with this account, which the session proved.
    pub fn account(account: u128) -> Self {
        Self::Identifier {
            kind: Self::ACCOUNT.to_owned(),
            value: account.to_string(),
        }
    }

    /// The number of the account, if it is one.
    pub fn account_id(&self) -> Option<u128> {
        match self {
            Self::Identifier { kind, value } if kind == Self::ACCOUNT => value.parse().ok(),
            _ => None,
        }
    }

    /// Whoever calls itself this on a server without accounts.
    pub fn dev(name: impl Into<String>) -> Self {
        Self::Identifier {
            kind: Self::DEV.to_owned(),
            value: name.into(),
        }
    }

    /// Whether anybody can claim to be this one.
    pub fn is_spoofable(&self) -> bool {
        matches!(self, Self::Identifier { kind, .. } if kind == Self::DEV)
    }
}

/// A word that is no principal or no name.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AceError {
    /// It is neither a player nor a group.
    #[error("a principal is identifier:<type>:<value> or group.<name>")]
    Principal,
    /// It has a character that names do not have.
    #[error("{0} is made of [A-Za-z0-9_-] and single dots")]
    Name(&'static str),
}

/// The plan writes groups as `group.<name>` in its example and `group:<name>` in its text, so both
/// are read.
impl FromStr for Principal {
    type Err = AceError;

    fn from_str(word: &str) -> Result<Self, AceError> {
        let group = word.strip_prefix("group.");
        if let Some(name) = group.or_else(|| word.strip_prefix("group:")) {
            return dotted(name, "a group name").map(Self::Group);
        }
        let parts = word
            .strip_prefix("identifier:")
            .and_then(|rest| rest.split_once(':'))
            .filter(|(kind, value)| !kind.is_empty() && !value.is_empty());
        let (kind, value) = parts.ok_or(AceError::Principal)?;
        Ok(Self::Identifier {
            kind: kind.to_owned(),
            value: value.to_owned(),
        })
    }
}

/// Words joined by dots, such as `command.kick`.
fn dotted(word: &str, what: &'static str) -> Result<String, AceError> {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    let valid = |part: &str| !part.is_empty() && part.bytes().all(allowed);
    if word.split('.').all(valid) {
        Ok(word.to_owned())
    } else {
        Err(AceError::Name(what))
    }
}

/// One right of `[rights]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AceRule {
    /// Whom it is about.
    pub principal: Principal,
    /// What it allows or denies, such as `command.kick`.
    pub ace: String,
    /// `true` for `allow`, `false` for `deny`.
    pub allow: bool,
}

impl AceRule {
    /// A rule for `principal` as an operator writes them.
    pub fn parse(principal: &str, ace: &str, allow: bool) -> Result<Self, AceError> {
        Ok(Self {
            principal: principal.parse()?,
            ace: dotted(ace, "an ACE")?,
            allow,
        })
    }
}

/// One member of one group of `[groups]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    /// The new member: a player, or a whole group.
    pub member: Principal,
    /// The name of the group it joins.
    pub group: String,
}

/// All that `server.toml` says about players.
#[derive(Clone, Debug, Default)]
pub struct AcePolicy {
    /// `[rights]`.
    pub rules: Vec<AceRule>,
    /// `[groups]`.
    pub memberships: Vec<Membership>,
}

impl AcePolicy {
    /// What `player` may do, with every group it is in. Asked once per session.
    pub fn resolve(&self, player: &Principal) -> AceSet {
        let mut held = vec![player.clone()];
        let mut next = 0;
        // A group that is already held is not looked at again, so a circle ends.
        while let Some(member) = held.get(next).cloned() {
            for joined in self.memberships.iter().filter(|it| it.member == member) {
                let group = Principal::Group(joined.group.clone());
                if !held.contains(&group) {
                    held.push(group);
                }
            }
            next += 1;
        }
        let about = |allow: bool| {
            let rules = self.rules.iter();
            let rules = rules.filter(|it| it.allow == allow && held.contains(&it.principal));
            rules.map(|it| it.ace.clone()).collect::<BTreeSet<_>>()
        };
        let denied = about(false);
        AceSet(about(true).difference(&denied).cloned().collect())
    }

    /// Whether a line is about a player that anybody can claim to be.
    pub fn is_spoofable(&self) -> bool {
        let rules = self.rules.iter().map(|it| &it.principal);
        let members = self.memberships.iter().map(|it| &it.member);
        rules.chain(members).any(Principal::is_spoofable)
    }
}

/// What one player may do. Nothing, by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AceSet(BTreeSet<String>);

impl AceSet {
    /// Whether the player holds `ace`.
    pub fn allows(&self, ace: &str) -> bool {
        self.0.contains(ace)
    }
}
