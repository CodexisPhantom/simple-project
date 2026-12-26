//! The tables of `server.toml` about resources and players (scripting.md §10.6, §10.8). The server
//! reads the other tables of the file itself.
//!
//! An unknown name in any of them fails the boot with its line: a typo in an operator's file is an
//! error, not a setting that quietly does nothing.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use sixm_security::ace::{AcePolicy, AceRule, Membership, Principal};
use sixm_security::capability::{Grant, GrantRule};
use thiserror::Error;
use toml::Spanned;

use super::convar::ConvarSet;
use crate::manifest::{LimitCaps, ResourceName};

/// Something in `server.toml` that cannot be used. It never quotes a value, which may be a secret.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub struct ConfigError {
    /// The line, from 1.
    pub line: usize,
    /// The name or table header on it, or nothing when the line has none.
    pub name: String,
    /// What is wrong with it.
    pub reason: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: ", self.line)?;
        if !self.name.is_empty() {
            write!(f, "{}: ", self.name)?;
        }
        f.write_str(&self.reason)
    }
}

impl ConfigError {
    /// What the TOML parser said of `text`, without the piece of the file it quotes.
    pub fn from_toml(text: &str, error: &toml::de::Error) -> Self {
        // It says "invalid type: string \"hunter2\", expected u32".
        let message = error.message();
        let quotes = ["invalid type", "invalid value", "unknown variant"];
        let reason = match message.split_once(", expected ") {
            Some((said, expected)) if quotes.iter().any(|it| said.starts_with(it)) => {
                format!("expected {expected}")
            }
            _ => message.to_owned(),
        };
        let at = error.span().map_or(0, |span| span.start);
        Self::at(text, at, reason)
    }

    fn at(text: &str, offset: usize, reason: impl Into<String>) -> Self {
        let before = &text.as_bytes()[..offset.min(text.len())];
        let line = before.iter().filter(|&&byte| byte == b'\n').count() + 1;
        let found = text.lines().nth(line - 1).unwrap_or_default().trim();
        // What is before the `=` is a name. A line without one may be a piece of a value.
        let name = match found.split_once('=') {
            Some((name, _)) => name.trim(),
            None if found.starts_with('[') && found.ends_with(']') => found,
            None => "",
        };
        Self {
            line,
            name: name.to_owned(),
            reason: reason.into(),
        }
    }
}

/// What is done to a resource once the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start it when it does not run.
    Ensure,
    /// Start it, or restart it when it runs.
    Start,
    /// Stop it.
    Stop,
    /// Stop it, then start it.
    Restart,
}

/// One key of `[trusted_keys]`, as written: the trust store decides whether it is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedKey {
    /// The name signatures refer to it by.
    pub key_id: String,
    /// The public key in base64.
    pub public_key: String,
}

/// Everything `server.toml` says of resources and players.
#[derive(Clone, Debug, Default)]
pub struct ServerConfig {
    /// `[convars.server]`, `[convars.shared]` and `[convars.secret]`.
    pub convars: ConvarSet,
    /// `[resources] start`, in order.
    pub resources: Vec<(Action, ResourceName)>,
    /// `[capabilities.<resource>]`: what is revoked comes after what is granted, and wins.
    pub grants: Vec<(ResourceName, GrantRule)>,
    /// `[rights]` and `[groups]`.
    pub aces: AcePolicy,
    /// `[trusted_keys]`.
    pub trusted_keys: Vec<TrustedKey>,
    /// `max_memory_mb`, `max_cpu_ms_per_tick` and `max_threads` of `[resources]`: how far the
    /// `[limits]` of a resource may go. The last one is also what a resource without `threads` gets.
    pub limit_caps: LimitCaps,
    /// `[resources] dev_mode`, when it is there.
    pub dev_mode: Option<bool>,
}

impl ServerConfig {
    /// What `[capabilities.<resource>]` says, for
    /// [`CapabilitySet::granted`](sixm_security::capability::CapabilitySet::granted).
    pub fn grants_of(&self, resource: &ResourceName) -> Vec<GrantRule> {
        let about = self.grants.iter().filter(|(name, _)| name == resource);
        about.map(|(_, rule)| rule.clone()).collect()
    }
}

/// The whole file. What the server reads itself is only allowed here.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    resources: ResourcesTable,
    capabilities: BTreeMap<Resource, CapabilitiesTable>,
    convars: ConvarsTable,
    groups: BTreeMap<Group, Vec<Member>>,
    rights: BTreeMap<Member, RightsTable>,
    trusted_keys: BTreeMap<String, String>,
    #[serde(rename = "schema")]
    _schema: IgnoredAny,
    #[serde(rename = "log")]
    _log: IgnoredAny,
    #[serde(rename = "server")]
    _server: IgnoredAny,
    #[serde(rename = "net")]
    _net: IgnoredAny,
    #[serde(rename = "services")]
    _services: IgnoredAny,
    #[serde(rename = "environment")]
    _environment: IgnoredAny,
    #[serde(rename = "spawn")]
    _spawn: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ResourcesTable {
    start: Vec<Resource>,
    dev_mode: Option<bool>,
    max_memory_mb: Option<NonZeroU32>,
    max_threads: Option<NonZeroU32>,
    max_cpu_ms_per_tick: Option<Milliseconds>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CapabilitiesTable {
    grant: Vec<Granted>,
    revoke: Vec<Granted>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConvarsTable {
    server: BTreeMap<String, Spanned<Text>>,
    shared: BTreeMap<String, Spanned<Text>>,
    secret: BTreeMap<String, Spanned<Text>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RightsTable {
    allow: Vec<Ace>,
    deny: Vec<Ace>,
}

/// A name checked while the file is read, so that the error has its line.
macro_rules! checked {
    ($(#[$doc:meta])* $name:ident($type:ty) = $check:expr) => {
        $(#[$doc])*
        #[derive(Deserialize)]
        #[serde(try_from = "String")]
        struct $name($type);

        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(word: String) -> Result<Self, String> {
                let check: fn(&str) -> Result<$type, String> = $check;
                check(&word).map(Self)
            }
        }
    };
}

checked!(
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    Resource(ResourceName) = ResourceName::checked
);
checked!(
    /// A capability, or `command.<name>`.
    Granted(Grant) = |word| Grant::parse(word).map_err(|error| error.to_string())
);
checked!(
    /// The name of a group, without `group.`.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    Group(String) = |word| match format!("group.{word}").parse() {
        Ok(Principal::Group(name)) => Ok(name),
        Ok(_) => Err("not the name of a group".to_owned()),
        Err(error) => Err(error.to_string()),
    }
);
checked!(
    /// A player or a group.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    Member(Principal) = |word| word.parse().map_err(|error: sixm_security::ace::AceError| {
        error.to_string()
    })
);
checked!(
    /// A right, such as `command.kick`.
    Ace(String) = |word| AceRule::parse("group.any", word, true)
        .map(|rule| rule.ace)
        .map_err(|error| error.to_string())
);

#[derive(Deserialize)]
#[serde(try_from = "f64")]
struct Milliseconds(f64);

impl TryFrom<f64> for Milliseconds {
    type Error = &'static str;

    fn try_from(number: f64) -> Result<Self, Self::Error> {
        let is_one = number.is_finite() && number > 0.0;
        is_one
            .then_some(Self(number))
            .ok_or("expected a number above 0")
    }
}

/// The value of a convar: a text, or a number or boolean taken as its text.
struct Text(String);

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct AsText;

        const WHAT: &str = "a text, a number or a boolean (a name with a dot goes in quotes)";

        impl<'de> Visitor<'de> for AsText {
            type Value = Text;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(WHAT)
            }

            fn visit_str<E>(self, value: &str) -> Result<Text, E> {
                Ok(Text(value.to_owned()))
            }

            fn visit_bool<E>(self, value: bool) -> Result<Text, E> {
                Ok(Text(value.to_string()))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Text, E> {
                Ok(Text(value.to_string()))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Text, E> {
                Ok(Text(value.to_string()))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Text, E> {
                // `{:?}` keeps the `.0` of `1.0`.
                Ok(Text(format!("{value:?}")))
            }

            // `a.b = 1` is a table `a` in TOML, and so is a date.
            fn visit_map<A: MapAccess<'de>>(self, _: A) -> Result<Text, A::Error> {
                Err(serde::de::Error::custom(format!("expected {WHAT}")))
            }
        }

        from.deserialize_any(AsText)
    }
}

/// Reads the text of a `server.toml`.
pub fn parse_server_toml(text: &str) -> Result<ServerConfig, ConfigError> {
    // Some editors put a byte order mark in front.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let file: File = toml::from_str(text).map_err(|error| ConfigError::from_toml(text, &error))?;
    let ResourcesTable {
        start,
        dev_mode,
        max_memory_mb,
        max_threads,
        max_cpu_ms_per_tick,
    } = file.resources;

    let mut limit_caps = LimitCaps::default();
    if let Some(memory) = max_memory_mb {
        limit_caps.memory_mb = memory.get();
    }
    if let Some(threads) = max_threads {
        limit_caps.threads = threads.get();
    }
    if let Some(Milliseconds(cpu)) = max_cpu_ms_per_tick {
        limit_caps.cpu_ms_per_tick = cpu;
    }

    let mut grants = Vec::new();
    for (Resource(resource), table) in file.capabilities {
        let rules = [(table.grant, true), (table.revoke, false)];
        for (named, allow) in rules {
            grants.extend(named.into_iter().map(|Granted(grant)| {
                let rule = GrantRule { grant, allow };
                (resource.clone(), rule)
            }));
        }
    }

    let mut aces = AcePolicy::default();
    for (Group(group), members) in file.groups {
        aces.memberships
            .extend(members.into_iter().map(|Member(member)| {
                let group = group.clone();
                Membership { member, group }
            }));
    }
    for (Member(principal), table) in file.rights {
        for (named, allow) in [(table.allow, true), (table.deny, false)] {
            aces.rules.extend(named.into_iter().map(|Ace(ace)| {
                let principal = principal.clone();
                AceRule {
                    principal,
                    ace,
                    allow,
                }
            }));
        }
    }

    let trusted_keys = file.trusted_keys.into_iter();
    Ok(ServerConfig {
        convars: convars(text, file.convars)?,
        resources: (start.into_iter())
            .map(|Resource(name)| (Action::Ensure, name))
            .collect(),
        grants,
        aces,
        trusted_keys: trusted_keys
            .map(|(key_id, public_key)| TrustedKey { key_id, public_key })
            .collect(),
        limit_caps,
        dev_mode,
    })
}

fn convars(text: &str, table: ConvarsTable) -> Result<ConvarSet, ConfigError> {
    let mut convars = ConvarSet::default();
    let tables = [
        (table.server, false, false),
        (table.shared, true, false),
        (table.secret, false, true),
    ];
    for (values, replicated, secret) in tables {
        for (name, value) in values {
            let at = value.span().start;
            let fail = |reason: String| ConfigError::at(text, at, reason);
            if convars.get(&name).is_some() {
                return Err(fail(
                    "the name is in another table of convars too".to_owned(),
                ));
            }
            if secret {
                let marked = convars.mark_secret(&name);
                marked.map_err(|error| fail(error.to_string()))?;
            }
            let Text(value) = value.into_inner();
            let set = convars.set(&name, &value, replicated, None);
            set.map_err(|error| fail(error.to_string()))?;
        }
    }
    Ok(convars)
}

#[cfg(test)]
mod tests {
    use super::{
        AcePolicy, AceRule, Action, Membership, Principal, ServerConfig, TrustedKey,
        parse_server_toml,
    };
    use crate::manifest::{LimitCaps, ResourceName};
    use sixm_security::ResourceMode;
    use sixm_security::capability::{Capability, CapabilitySet, Side};

    const VALID: &str = include_str!("../../tests/fixtures/server_toml/valid.toml");
    const ACCOUNT: &str = "123456789012345678901234567890";

    fn name(name: &str) -> ResourceName {
        ResourceName::parse(name).expect("valid")
    }

    fn group(name: &str) -> Principal {
        Principal::Group(name.to_owned())
    }

    #[test]
    fn valid_fixture_has_every_table() {
        let config = parse_server_toml(VALID).expect("valid");
        let ServerConfig {
            convars,
            resources,
            grants,
            aces:
                AcePolicy {
                    rules: aces,
                    memberships,
                },
            trusted_keys,
            limit_caps,
            dev_mode,
        } = &config;
        assert_eq!(convars.get("sv_motd_text"), Some("Welcome # not \"here\""));
        assert_eq!(convars.get("max_cars"), Some("12"));
        assert_eq!(convars.get("voice.range"), Some("1.0"));
        assert_eq!(convars.get("rain"), Some("false"));
        assert_eq!(
            convars.replicated().collect::<Vec<_>>(),
            [("locale", "fr"), ("sv_motd_text", "Welcome # not \"here\"")]
        );
        assert!(convars.is_secret("db_url") && convars.is_secret("api_secret"));
        assert_eq!(
            resources[..],
            [
                (Action::Ensure, name("chat")),
                (Action::Ensure, name("bank")),
            ]
        );
        assert_eq!(grants.len(), 4);
        let account = Principal::Identifier {
            kind: "account".to_owned(),
            value: ACCOUNT.to_owned(),
        };
        let rule = |principal, ace: &str, allow| AceRule {
            principal,
            ace: ace.to_owned(),
            allow,
        };
        assert_eq!(
            aces[..],
            [
                rule(account.clone(), "bank.withdraw", false),
                rule(group("admin"), "command.kick", true),
            ]
        );
        let joins = |member| Membership {
            member,
            group: "mod".to_owned(),
        };
        assert_eq!(memberships[..], [joins(account), joins(group("admin"))]);
        let key = TrustedKey {
            key_id: "studio-1".to_owned(),
            public_key: "MCowBQYDK2VwAyEA/+8=".to_owned(),
        };
        assert_eq!(trusted_keys[..], [key]);
        let caps = LimitCaps {
            memory_mb: 64,
            cpu_ms_per_tick: 0.75,
            threads: 128,
        };
        assert_eq!((*limit_caps, *dev_mode), (caps, Some(true)));
    }

    #[test]
    fn what_is_revoked_wins() {
        let config = parse_server_toml(VALID).expect("valid");
        let granted = |resource| {
            let (declared, rules) = (CapabilitySet::default(), config.grants_of(&name(resource)));
            CapabilitySet::granted(&declared, Side::Server, ResourceMode::Strict, &rules)
        };
        assert!(granted("bank").grants(Capability::ConvarRead));
        assert!(granted("bank").grants_command("kick"));
        assert!(!granted("bank").grants(Capability::ConvarWrite));
        assert!(!granted("chat").grants(Capability::ConvarRead));
    }

    #[test]
    fn a_mistake_names_the_line_and_the_name() {
        for (text, line, said) in [
            ("[resource]\nstart = []\n", 1, "unknown field `resource`"),
            (
                "[resources]\n\nstrat = [\"chat\"]\n",
                3,
                "unknown field `strat`",
            ),
            (
                "[resources]\nstart = [\"Chat\"]\n",
                2,
                "start: resource name",
            ),
            (
                "[resources]\ndev_mode = 1\n",
                2,
                "dev_mode: expected a boolean",
            ),
            ("[resources]\nmax_threads = 0\n", 2, "max_threads: expected"),
            (
                "[resources]\nmax_cpu_ms_per_tick = inf\n",
                2,
                "expected a number above 0",
            ),
            ("[capabilities.Bank]\ngrant = []\n", 1, "resource name"),
            (
                "[capabilities.bank]\ngrant = [\"convar.raed\"]\n",
                2,
                "grant: ",
            ),
            (
                "[capabilities.bank]\nallow = []\n",
                2,
                "unknown field `allow`",
            ),
            (
                "[convars.server]\n\"a b\" = 1\n",
                2,
                "\"a b\": a convar name",
            ),
            ("[convars.server]\na.b = 1\n", 2, "goes in quotes"),
            ("[convars.server]\na = [1]\n", 2, "a: expected a text"),
            (
                "[convars.server]\na = 1\n[convars.shared]\na = 2\n",
                4,
                "in another table",
            ),
            ("[convars.client]\n", 1, "unknown field `client`"),
            ("[groups]\n\"a b\" = []\n", 2, "a group name"),
            ("[groups]\nmod = [\"bob\"]\n", 2, "mod: a principal is"),
            ("[rights.\"admin\"]\nallow = []\n", 1, "a principal is"),
            (
                "[rights.\"group.admin\"]\nallow = [\"a..b\"]\n",
                2,
                "an ACE is made of",
            ),
            (
                "[trusted_keys]\na = \"AA==\"\na = \"AB==\"\n",
                3,
                "duplicate key",
            ),
            ("sv_dev_mode 1\n", 1, ""),
        ] {
            let error = parse_server_toml(text).expect_err(text);
            assert_eq!(error.line, line, "{text}: {error}");
            assert!(error.to_string().contains(said), "{text}: {error}");
        }
    }

    /// An error ends up in a log and on a screen.
    #[test]
    fn errors_do_not_show_values() {
        for text in [
            "[convars.secret]\npass = \"hunter2\n",
            "[convars.secret]\npass = \"hunter2\" x\n",
            "[convars.secret]\npass = [\"hunter2\"]\n",
            "[convars.secret]\npass = \"hunter2\\q\"\n",
            "[convars.secret]\npass = \"\"\"\nhunter2\n",
            "[convars.secret]\npass = \"hunter2\\u0001\"\n",
            "[resources]\nmax_threads = \"hunter2\"\n",
            "[resources]\ndev_mode = \"hunter2\"\n",
            "convars = \"hunter2\"\n",
        ] {
            let error = parse_server_toml(text).expect_err(text).to_string();
            assert!(!error.contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn an_empty_file_and_a_byte_order_mark_are_fine() {
        assert!(parse_server_toml("").expect("empty").convars.is_empty());
        let text = "\u{feff}[convars.server]\r\na = 1\r\n";
        let config = parse_server_toml(text).expect("valid");
        assert_eq!(config.convars.get("a"), Some("1"));
    }
}
