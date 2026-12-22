//! The grammar of `server.cfg` (scripting.md §10.6, §10.8).
//!
//! One directive per line, words separated by blanks. A word may be quoted, which is the only way
//! to put a blank or a `#` in it; `\"` and `\\` stand for themselves inside quotes. `#` starts a
//! comment. Anything else fails the boot with its line: a typo in an operator's file is an error,
//! not a line that quietly does nothing.

use sixm_security::capability::{Grant, GrantRule};
use thiserror::Error;

use super::convar::ConvarSet;
use crate::manifest::{LimitCaps, ResourceName};

/// A line of `server.cfg` that cannot be used. It never quotes a value, which may be a secret.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("line {line}: {directive}: {reason}")]
pub struct ConfigError {
    /// The line, from 1.
    pub line: usize,
    /// Its first word.
    pub directive: String,
    /// What is wrong with it.
    pub reason: String,
}

/// What a line does to a resource once the server runs.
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

/// Who an ACE line is about (scripting.md §10.8).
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

/// One `add_ace` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AceRule {
    /// Whom it is about.
    pub principal: Principal,
    /// What it allows or denies, such as `command.kick`.
    pub ace: String,
    /// `true` for `allow`, `false` for `deny`.
    pub allow: bool,
}

/// One `add_principal` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    /// The new member: a player, or a whole group.
    pub member: Principal,
    /// The name of the group it joins.
    pub group: String,
}

/// One `sv_trusted_key` line, as written: the trust store decides whether the key is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedKey {
    /// The name signatures refer to it by.
    pub key_id: String,
    /// The public key in base64.
    pub public_key: String,
}

/// Everything `server.cfg` says.
#[derive(Clone, Debug, Default)]
pub struct ServerConfig {
    /// `set`, `setr` and `secret`.
    pub convars: ConvarSet,
    /// `ensure`, `start`, `stop` and `restart`, in order.
    pub resources: Vec<(Action, ResourceName)>,
    /// `grant` and `revoke`, in order: a later line wins.
    pub grants: Vec<(ResourceName, GrantRule)>,
    /// `add_ace`.
    pub aces: Vec<AceRule>,
    /// `add_principal`.
    pub memberships: Vec<Membership>,
    /// `sv_trusted_key`.
    pub trusted_keys: Vec<TrustedKey>,
    /// `sv_max_memory_mb`, `sv_max_cpu_ms_per_tick` and `sv_max_threads`: how far the `[limits]`
    /// of a resource may go.
    pub limit_caps: LimitCaps,
    /// `sv_dev_mode`, when there is such a line.
    pub dev_mode: Option<bool>,
}

impl ServerConfig {
    /// The `grant` and `revoke` lines about `resource`, for
    /// [`CapabilitySet::granted`](sixm_security::capability::CapabilitySet::granted).
    pub fn grants_of(&self, resource: &ResourceName) -> Vec<GrantRule> {
        let about = self.grants.iter().filter(|(name, _)| name == resource);
        about.map(|(_, rule)| rule.clone()).collect()
    }
}

/// Reads the text of a `server.cfg`.
pub fn parse_server_cfg(text: &str) -> Result<ServerConfig, ConfigError> {
    let mut config = ServerConfig::default();
    // Some editors put a byte order mark in front.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, line) in text.lines().enumerate() {
        let fail = |directive: &str, reason: String| ConfigError {
            line: index + 1,
            directive: directive.to_owned(),
            reason,
        };
        let words = split(line).map_err(|reason| {
            let directive = line.split_whitespace().next().unwrap_or_default();
            fail(directive, reason.to_owned())
        })?;
        if let Some((directive, args)) = words.split_first() {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            apply(&mut config, directive, &args).map_err(|reason| fail(directive, reason))?;
        }
    }
    Ok(config)
}

fn apply(config: &mut ServerConfig, directive: &str, args: &[&str]) -> Result<(), String> {
    match directive {
        "ensure" => act(config, Action::Ensure, args),
        "start" => act(config, Action::Start, args),
        "stop" => act(config, Action::Stop, args),
        "restart" => act(config, Action::Restart, args),
        "set" | "setr" => {
            let [name, value] = expect(args, "<name> <value>")?;
            let set = config.convars.set(name, value, directive == "setr", None);
            set.map_err(|error| error.to_string())
        }
        "secret" => {
            let [name] = expect(args, "<name>")?;
            let marked = config.convars.mark_secret(name);
            marked.map_err(|error| error.to_string())
        }
        "grant" | "revoke" => {
            let [resource, capability] = expect(args, "<resource> <capability>")?;
            let rule = GrantRule {
                grant: Grant::parse(capability).map_err(|error| error.to_string())?,
                allow: directive == "grant",
            };
            config.grants.push((ResourceName::checked(resource)?, rule));
            Ok(())
        }
        "add_ace" => {
            let [principal, ace, verdict] = expect(args, "<principal> <ace> allow|deny")?;
            config.aces.push(AceRule {
                principal: principal_from(principal)?,
                ace: dotted(ace, "an ACE")?,
                allow: match verdict {
                    "allow" => true,
                    "deny" => false,
                    _ => return Err("the last word is allow or deny".to_owned()),
                },
            });
            Ok(())
        }
        "add_principal" => {
            let [member, group] = expect(args, "<principal> group.<name>")?;
            let member = principal_from(member)?;
            let Principal::Group(group) = principal_from(group)? else {
                return Err("only a group has members".to_owned());
            };
            config.memberships.push(Membership { member, group });
            Ok(())
        }
        _ => apply_setting(config, directive, args),
    }
}

/// The `sv_*` lines.
fn apply_setting(config: &mut ServerConfig, directive: &str, args: &[&str]) -> Result<(), String> {
    match directive {
        "sv_trusted_key" => {
            let [key_id, public_key] = expect(args, "<key-id> <base64>")?;
            if config.trusted_keys.iter().any(|key| key.key_id == key_id) {
                return Err(format!("the key {key_id} is there twice"));
            }
            config.trusted_keys.push(TrustedKey {
                key_id: key_id.to_owned(),
                public_key: public_key.to_owned(),
            });
        }
        "sv_dev_mode" => {
            let [mode] = expect(args, "0|1")?;
            config.dev_mode = Some(match mode {
                "0" => false,
                "1" => true,
                _ => return Err("expected 0 or 1".to_owned()),
            });
        }
        "sv_max_memory_mb" => config.limit_caps.memory_mb = positive(args)?,
        "sv_max_threads" => config.limit_caps.threads = positive(args)?,
        "sv_max_cpu_ms_per_tick" => {
            let [number] = expect(args, "<number>")?;
            let cap = number.parse().ok();
            config.limit_caps.cpu_ms_per_tick = cap
                .filter(|cap: &f64| cap.is_finite() && *cap > 0.0)
                .ok_or("expected a number above 0")?;
        }
        _ => return Err("unknown directive".to_owned()),
    }
    Ok(())
}

fn act(config: &mut ServerConfig, action: Action, args: &[&str]) -> Result<(), String> {
    let [resource] = expect(args, "<resource>")?;
    let resource = ResourceName::checked(resource)?;
    config.resources.push((action, resource));
    Ok(())
}

fn expect<'a, const N: usize>(args: &[&'a str], usage: &str) -> Result<[&'a str; N], String> {
    <[&str; N]>::try_from(args).map_err(|_| format!("expected {usage}"))
}

fn positive(args: &[&str]) -> Result<u32, String> {
    let [number] = expect(args, "<number>")?;
    let number = number.parse().ok().filter(|&number| number > 0);
    number.ok_or_else(|| "expected a whole number above 0".to_owned())
}

/// The plan writes groups as `group.<name>` in its example and `group:<name>` in its text, so
/// both are read.
fn principal_from(word: &str) -> Result<Principal, String> {
    if let Some(name) = word
        .strip_prefix("group.")
        .or_else(|| word.strip_prefix("group:"))
    {
        return dotted(name, "a group name").map(Principal::Group);
    }
    let parts = word
        .strip_prefix("identifier:")
        .and_then(|rest| rest.split_once(':'))
        .filter(|(kind, value)| !kind.is_empty() && !value.is_empty());
    let Some((kind, value)) = parts else {
        return Err("a principal is identifier:<type>:<value> or group.<name>".to_owned());
    };
    Ok(Principal::Identifier {
        kind: kind.to_owned(),
        value: value.to_owned(),
    })
}

/// Words joined by dots, such as `command.kick`.
fn dotted(word: &str, what: &str) -> Result<String, String> {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    let valid = |part: &str| !part.is_empty() && part.bytes().all(allowed);
    if word.split('.').all(valid) {
        Ok(word.to_owned())
    } else {
        Err(format!("{what} is made of [A-Za-z0-9_-] and single dots"))
    }
}

/// The words of a line, without its comment.
fn split(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None | Some('#') => return Ok(words),
            Some('"') => {
                chars.next();
                words.push(quoted(&mut chars)?);
                if chars
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && *c != '#')
                {
                    return Err("a blank is missing after a closing quote");
                }
            }
            Some(_) => {
                let mut word = String::new();
                while let Some(c) = chars.next_if(|c| !c.is_whitespace() && *c != '#') {
                    if c == '"' {
                        return Err("a quote in the middle of a word");
                    }
                    word.push(c);
                }
                words.push(word);
            }
        }
    }
}

/// The rest of a quoted word, after its opening quote.
fn quoted(chars: &mut impl Iterator<Item = char>) -> Result<String, &'static str> {
    let mut word = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Ok(word),
            '\\' => match chars.next() {
                Some(c @ ('"' | '\\')) => word.push(c),
                _ => return Err("only \\\" and \\\\ are escapes"),
            },
            _ => word.push(c),
        }
    }
    Err("a quote is not closed")
}

#[cfg(test)]
mod tests {
    use super::{
        AceRule, Action, Membership, Principal, ServerConfig, TrustedKey, parse_server_cfg, split,
    };
    use crate::manifest::{LimitCaps, ResourceName};
    use sixm_security::admission::AdmissionMode;
    use sixm_security::capability::{Capability, CapabilitySet, Side};

    fn name(name: &str) -> ResourceName {
        ResourceName::parse(name).expect("valid")
    }

    fn group(name: &str) -> Principal {
        Principal::Group(name.to_owned())
    }

    #[test]
    fn valid_fixture_has_every_directive() {
        let text = include_str!("../../tests/fixtures/cfg/valid.cfg");
        let config = parse_server_cfg(text).expect("valid");
        let ServerConfig {
            convars,
            resources,
            grants,
            aces,
            memberships,
            trusted_keys,
            limit_caps,
            dev_mode,
        } = &config;
        assert_eq!(convars.get("sv_motd_text"), Some("Welcome # not \"here\""));
        assert_eq!(convars.get("max_cars"), Some("12"));
        assert_eq!(
            convars.replicated().collect::<Vec<_>>(),
            [("locale", "fr"), ("sv_motd_text", "Welcome # not \"here\"")]
        );
        assert!(convars.is_secret("db_url") && convars.is_secret("api_secret"));
        assert_eq!(
            resources[..],
            [
                (Action::Ensure, name("chat")),
                (Action::Start, name("bank")),
                (Action::Restart, name("bank")),
                (Action::Stop, name("old-hud")),
            ]
        );
        assert_eq!(grants.len(), 4);
        let account = Principal::Identifier {
            kind: "account".to_owned(),
            value: "123456789012345678901234567890".to_owned(),
        };
        assert_eq!(
            aces[..],
            [
                AceRule {
                    principal: group("admin"),
                    ace: "command.kick".to_owned(),
                    allow: true,
                },
                AceRule {
                    principal: account.clone(),
                    ace: "bank.withdraw".to_owned(),
                    allow: false,
                },
            ]
        );
        let joins = |member, group: &str| Membership {
            member,
            group: group.to_owned(),
        };
        assert_eq!(
            memberships[..],
            [joins(account, "mod"), joins(group("admin"), "mod")]
        );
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
    fn a_later_revoke_wins() {
        let text = include_str!("../../tests/fixtures/cfg/valid.cfg");
        let config = parse_server_cfg(text).expect("valid");
        let granted = |resource| {
            let (declared, rules) = (CapabilitySet::default(), config.grants_of(&name(resource)));
            CapabilitySet::granted(&declared, Side::Server, AdmissionMode::Licensed, &rules)
        };
        assert!(granted("bank").grants(Capability::ConvarRead));
        assert!(granted("bank").grants_command("kick"));
        assert!(!granted("bank").grants(Capability::ConvarWrite));
        assert!(!granted("chat").grants(Capability::ConvarRead));
    }

    #[test]
    fn invalid_fixtures_name_the_directive_and_the_line() {
        for (text, line, directive, reason) in [
            (
                include_str!("../../tests/fixtures/cfg/unknown_directive.cfg"),
                4,
                "ensrue",
                "unknown directive",
            ),
            (
                include_str!("../../tests/fixtures/cfg/bad_line.cfg"),
                7,
                "set",
                "expected <name> <value>",
            ),
        ] {
            let error = parse_server_cfg(text).expect_err("invalid");
            assert_eq!((error.line, error.directive.as_str()), (line, directive));
            assert_eq!(error.reason, reason);
            assert_eq!(
                error.to_string(),
                format!("line {line}: {directive}: {reason}")
            );
        }
    }

    #[test]
    fn every_directive_checks_its_words() {
        for line in [
            "ensure",
            "ensure Chat",
            "ensure chat bank",
            "start ../chat",
            "set a b c",
            "set \"a b\" c",
            "secret",
            "grant bank",
            "grant bank convar.raed",
            "revoke bank command.",
            "add_ace group.admin command.kick maybe",
            "add_ace admin command.kick allow",
            "add_ace group. command.kick allow",
            "add_ace identifier:account: command.kick allow",
            "add_ace group.admin command..kick allow",
            "add_principal group.admin identifier:dev:bob",
            "sv_trusted_key studio-1",
            "sv_dev_mode yes",
            "sv_max_memory_mb 0",
            "sv_max_threads -1",
            "sv_max_cpu_ms_per_tick inf",
            "sv_maxclients 64",
            "ENSURE chat",
            "set a \"b",
            "set a \"b\"c",
            "set a b\"c\"",
            "set a \"\\n\"",
        ] {
            let error = parse_server_cfg(line).expect_err(line);
            assert_eq!(error.line, 1, "{line}");
        }
        let twice = "sv_trusted_key a AA==\nsv_trusted_key a AB==";
        assert_eq!(parse_server_cfg(twice).expect_err("twice").line, 2);
    }

    /// An error ends up in a log and on a screen.
    #[test]
    fn errors_do_not_show_values() {
        for line in ["set pass hunter2 x", "set a \"hunter2", "set pa$$ hunter2"] {
            let error = parse_server_cfg(line).expect_err(line).to_string();
            assert!(!error.contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn words_quotes_and_comments() {
        let words = |line| split(line).expect("valid");
        assert_eq!(words("  "), Vec::<String>::new());
        assert_eq!(words("# set a b"), Vec::<String>::new());
        assert_eq!(words("set\ta  b# c"), ["set", "a", "b"]);
        assert_eq!(
            words(r##"set a "" "b # \"c\\" # d"##),
            ["set", "a", "", "b # \"c\\"]
        );
        let config = parse_server_cfg("\u{feff}set a 1\r\nset b 2\r\n").expect("valid");
        assert_eq!(config.convars.get("a"), Some("1"));
        assert_eq!(config.convars.get("b"), Some("2"));
    }
}
