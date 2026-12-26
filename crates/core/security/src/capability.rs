//! What a resource may do: the capabilities it is granted, and the rules that
//! grant them.
//!
//! Deny by default. A manifest declares capabilities, the operator grants them,
//! and [`CapabilitySet::effective`] is what the Lua state gets; the generated
//! host functions ask [`CapabilitySet::check`] before they read an argument
//! (security.md §5.3, scripting.md §5).

#[path = "generated/capability.rs"]
mod generated;

use std::collections::BTreeSet;
use std::fmt;

use thiserror::Error;

use crate::error::Error;

pub use generated::{Capability, NEEDED_BY};

/// Prefix of a per-command grant (`command.kick`).
const COMMAND_PREFIX: &str = "command.";

/// How much a server trusts the resources that are installed on it (`[resources] dev_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceMode {
    /// For whoever writes them: no signature is needed, and most capabilities are granted.
    Developer,
    /// Only what the operator trusts and grants.
    Strict,
}

/// The side a resource's scripts run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The game server.
    Server,
    /// A player's game.
    Client,
}

/// What a capability gets when `server.toml` does not name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultGrant {
    /// No function on this side needs it, so it is neither asked nor given.
    Unused,
    /// Only a `grant` line gives it, in developer mode too.
    Explicit,
    /// Developer mode gives it to a resource that declares it.
    Developer,
    /// Every resource has it.
    Granted,
}

impl Capability {
    /// Every capability, in declaration order.
    pub const ALL: [Self; 17] = [
        Self::ConvarRead,
        Self::ConvarWrite,
        Self::GameNative,
        Self::GameRead,
        Self::GameSpawn,
        Self::GameWrite,
        Self::KvpRead,
        Self::KvpWrite,
        Self::NetTrigger,
        Self::PlayersAdmin,
        Self::PlayersBan,
        Self::PlayersRead,
        Self::ResourcesManage,
        Self::RoutingBucket,
        Self::StateBagRead,
        Self::StateBagWrite,
        Self::UiPage,
    ];

    /// The name used in a manifest and in `server.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConvarRead => "convar.read",
            Self::ConvarWrite => "convar.write",
            Self::GameNative => "game.native",
            Self::GameRead => "game.read",
            Self::GameSpawn => "game.spawn",
            Self::GameWrite => "game.write",
            Self::KvpRead => "kvp.read",
            Self::KvpWrite => "kvp.write",
            Self::NetTrigger => "net.trigger",
            Self::PlayersAdmin => "players.admin",
            Self::PlayersBan => "players.ban",
            Self::PlayersRead => "players.read",
            Self::ResourcesManage => "resources.manage",
            Self::RoutingBucket => "routing.bucket",
            Self::StateBagRead => "statebag.read",
            Self::StateBagWrite => "statebag.write",
            Self::UiPage => "ui.page",
        }
    }

    /// Reads a capability name.
    pub fn parse(name: &str) -> Result<Self, UnknownCapability> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.as_str() == name)
            .ok_or_else(|| UnknownCapability(name.to_owned()))
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// The defaults table of scripting.md §5.
    const fn default_grant(self, side: Side) -> DefaultGrant {
        use DefaultGrant::{Developer, Explicit, Granted, Unused};
        let (server, client) = match self {
            Self::GameRead => (Granted, Developer),
            Self::GameWrite => (Unused, Developer),
            Self::GameSpawn => (Explicit, Developer),
            Self::GameNative => (Unused, Explicit),
            Self::StateBagRead | Self::StateBagWrite | Self::NetTrigger => (Granted, Granted),
            Self::PlayersRead | Self::KvpRead | Self::KvpWrite => (Granted, Unused),
            Self::PlayersAdmin
            | Self::PlayersBan
            | Self::RoutingBucket
            | Self::ConvarRead
            | Self::ConvarWrite => (Developer, Unused),
            Self::ResourcesManage => (Developer, Developer),
            Self::UiPage => (Unused, Granted),
        };
        match side {
            Side::Server => server,
            Side::Client => client,
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A name that is neither a capability nor `command.<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown capability `{0}`")]
pub struct UnknownCapability(pub String);

/// One thing a resource can be granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    /// A named capability.
    Capability(Capability),
    /// Permission to handle one restricted command.
    Command(String),
}

impl Grant {
    /// Reads the last word of a `grant` or `revoke` line.
    pub fn parse(name: &str) -> Result<Self, UnknownCapability> {
        match name.strip_prefix(COMMAND_PREFIX) {
            Some(command) if !command.is_empty() && !command.contains(char::is_whitespace) => {
                Ok(Self::Command(command.to_owned()))
            }
            _ => Capability::parse(name).map(Self::Capability),
        }
    }
}

/// One capability of `grant` or `revoke` in `server.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRule {
    /// What the line names.
    pub grant: Grant,
    /// `true` for `grant`, `false` for `revoke`.
    pub allow: bool,
}

/// A set of capabilities and restricted commands. Empty by default, and an
/// empty set allows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitySet {
    bits: u32,
    commands: BTreeSet<String>,
}

impl CapabilitySet {
    /// What the operator allows a resource on one side. Later lines of `rules`
    /// win over earlier ones, any line wins over the developer-mode grant, and
    /// that one wins over the defaults.
    pub fn granted(declared: &Self, side: Side, mode: ResourceMode, rules: &[GrantRule]) -> Self {
        let mut granted = Self::default();
        for capability in Capability::ALL {
            let given = match capability.default_grant(side) {
                DefaultGrant::Granted => true,
                DefaultGrant::Developer => {
                    mode == ResourceMode::Developer && declared.grants(capability)
                }
                DefaultGrant::Explicit | DefaultGrant::Unused => false,
            };
            if given {
                granted.grant(capability);
            }
        }
        for rule in rules {
            granted.apply(rule);
        }
        granted.on_side(side)
    }

    /// What a resource gets: everything it declared, provided the operator
    /// granted all of it. Fails with the whole missing list otherwise.
    ///
    /// A capability `declared` holds for the other side only must be dropped
    /// first, with [`Self::on_side`].
    pub fn effective(declared: &Self, granted: &Self) -> Result<Self, MissingGrants> {
        let missing = declared.without(granted);
        if missing.is_empty() {
            Ok(declared.clone())
        } else {
            Err(MissingGrants(missing))
        }
    }

    /// The part of this set that means something on `side`.
    pub fn on_side(mut self, side: Side) -> Self {
        for capability in Capability::ALL {
            if capability.default_grant(side) == DefaultGrant::Unused {
                self.revoke(capability);
            }
        }
        self
    }

    /// What `rules` leaves granted that this declared set never asks for: the
    /// input of a lint warning, not an error.
    pub fn unrequested(&self, rules: &[GrantRule]) -> Self {
        let mut granted = Self::default();
        for rule in rules {
            granted.apply(rule);
        }
        granted.without(self)
    }

    /// Applies one of them.
    pub fn apply(&mut self, rule: &GrantRule) {
        match (&rule.grant, rule.allow) {
            (Grant::Capability(capability), true) => self.grant(*capability),
            (Grant::Capability(capability), false) => self.revoke(*capability),
            (Grant::Command(name), true) => {
                self.commands.insert(name.clone());
            }
            (Grant::Command(name), false) => {
                self.commands.remove(name);
            }
        }
    }

    /// Adds a capability.
    pub fn grant(&mut self, capability: Capability) {
        self.bits |= capability.bit();
    }

    /// Removes a capability.
    pub fn revoke(&mut self, capability: Capability) {
        self.bits &= !capability.bit();
    }

    /// Whether the set holds `capability`.
    pub const fn grants(&self, capability: Capability) -> bool {
        self.bits & capability.bit() != 0
    }

    /// The check every generated host function starts with.
    pub const fn check(&self, capability: Capability) -> Result<(), Error> {
        if self.grants(capability) {
            Ok(())
        } else {
            Err(Error::CapabilityDenied(capability))
        }
    }

    /// Whether the set holds `command.<name>`, for this exact name.
    pub fn grants_command(&self, name: &str) -> bool {
        self.commands.contains(name)
    }

    /// Whether the set holds nothing.
    pub fn is_empty(&self) -> bool {
        self.bits == 0 && self.commands.is_empty()
    }

    /// Everything in the set: capabilities, then commands by name.
    pub fn iter(&self) -> impl Iterator<Item = Grant> + '_ {
        Capability::ALL
            .into_iter()
            .filter(|capability| self.grants(*capability))
            .map(Grant::Capability)
            .chain(self.commands.iter().cloned().map(Grant::Command))
    }

    fn without(&self, other: &Self) -> Self {
        Self {
            bits: self.bits & !other.bits,
            commands: self.commands.difference(&other.commands).cloned().collect(),
        }
    }
}

impl FromIterator<Grant> for CapabilitySet {
    fn from_iter<I: IntoIterator<Item = Grant>>(grants: I) -> Self {
        let mut set = Self::default();
        for grant in grants {
            set.apply(&GrantRule { grant, allow: true });
        }
        set
    }
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capability(capability) => capability.fmt(f),
            Self::Command(name) => write!(f, "{COMMAND_PREFIX}{name}"),
        }
    }
}

/// Everything a resource declared and was not granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingGrants(pub CapabilitySet);

impl MissingGrants {
    /// The `server.toml` table that would let `resource` start, ready to paste.
    pub fn grant_table(&self, resource: &str) -> String {
        let grants = self.0.iter().map(|grant| format!("\"{grant}\""));
        let grants = grants.collect::<Vec<_>>().join(", ");
        format!("[capabilities.{resource}]\ngrant = [{grants}]\n")
    }
}

impl fmt::Display for MissingGrants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not granted: ")?;
        for (index, grant) in self.0.iter().enumerate() {
            let separator = if index == 0 { "" } else { ", " };
            write!(f, "{separator}{grant}")?;
        }
        Ok(())
    }
}

impl std::error::Error for MissingGrants {}
