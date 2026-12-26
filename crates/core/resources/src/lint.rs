//! What is likely wrong with a package that loads: `sixm lint` (scripting.md §7.8).
//!
//! It compares the scripts with the manifest. An error is what the host refuses as soon as the line
//! runs, a warning is what does nothing. It reads the words of a script and does not follow its
//! values, so a name built at run time is out of its sight, and it says nothing then.

mod tokens;

use std::collections::BTreeSet;
use std::fmt;

use camino::{Utf8Path, Utf8PathBuf};
use sixm_security::capability::{self, NEEDED_BY};

use crate::manifest::{Direction, Manifest};
use crate::package::ResourcePackage;
use crate::package::digest::MANIFEST_ENTRY_PATH;
use tokens::{Token, tokens};

/// How bad a [`Finding`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// It fails when it runs.
    Error,
    /// It has no effect.
    Warning,
}

/// One thing to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// How bad it is.
    pub level: Level,
    /// The file inside the package.
    pub file: Utf8PathBuf,
    /// The line in it, if it is about one.
    pub line: Option<u32>,
    /// What it is.
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.file.as_str())?;
        if let Some(line) = self.line {
            write!(formatter, ":{line}")?;
        }
        let level = match self.level {
            Level::Error => "error",
            Level::Warning => "warning",
        };
        write!(formatter, ": {level}: {}", self.message)
    }
}

/// The globals that are state bags. Reading and writing one looks the same from here.
const STATE_BAGS: [&str; 3] = ["Entity", "Player", "GlobalState"];
const STATE_CAPABILITIES: [&str; 2] = ["statebag.read", "statebag.write"];

/// Compares the scripts of a package with its manifest. The findings are sorted by file and line.
///
/// Whether a script is Luau at all is for Luau to say: `sixm_scripting::syntax`.
pub fn lint(package: &ResourcePackage) -> Vec<Finding> {
    let manifest = &package.manifest;
    let mut findings = Vec::new();
    let mut scripts = Vec::new();
    let files = [
        &manifest.shared_scripts,
        &manifest.client_scripts,
        &manifest.server_scripts,
    ];
    let files: BTreeSet<_> = files.into_iter().flatten().collect();
    for file in files {
        let read = package.read(file.as_str()).and_then(Result::ok);
        match read.map(String::from_utf8) {
            Some(Ok(source)) => scripts.push((file, source)),
            Some(Err(_)) => findings.push(error(file, None, "it is not UTF-8".to_owned())),
            None => findings.push(error(file, None, "it cannot be read".to_owned())),
        }
    }
    let scripts: Vec<_> = scripts
        .iter()
        .map(|(file, source)| (file.as_path(), tokens(source)))
        .collect();

    let mut seen = Seen {
        own: scripts.iter().flat_map(|(_, it)| defined(it)).collect(),
        ..Seen::default()
    };
    for (file, tokens) in &scripts {
        seen.look(manifest, file, tokens, &mut findings);
    }
    unused(manifest, &seen, &mut findings);
    findings.sort_by(|left, right| (&left.file, left.line).cmp(&(&right.file, right.line)));
    findings
}

fn error(file: &Utf8Path, line: Option<u32>, message: String) -> Finding {
    Finding {
        level: Level::Error,
        file: file.to_owned(),
        line,
        message,
    }
}

/// The names a script gives something of its own. A function of the host with one of them is out of
/// reach, in some place at least, so nothing is said about it.
fn defined<'a>(tokens: &[(u32, Token<'a>)]) -> Vec<&'a str> {
    let mut names = Vec::new();
    // Where the last name after a `local` is: a comma behind it is followed by another.
    let mut declared = None;
    for (index, (_, token)) in tokens.iter().enumerate() {
        let Token::Name(name) = token else {
            continue;
        };
        let before = |by: usize| index.checked_sub(by).map(|it| &tokens[it].1);
        let is_local = before(1) == Some(&Token::Name("local"))
            || (before(1) == Some(&Token::Sign(b',')) && declared == index.checked_sub(2));
        if is_local {
            declared = Some(index);
        }
        let mut after = tokens[index + 1..].iter().map(|(_, it)| it);
        let is_assigned =
            after.next() == Some(&Token::Sign(b'=')) && after.next() != Some(&Token::Sign(b'='));
        if is_local || is_assigned || before(1) == Some(&Token::Name("function")) {
            names.push(*name);
        }
    }
    names
}

/// What the scripts use.
#[derive(Default)]
struct Seen<'a> {
    /// The names that are not those of the host.
    own: BTreeSet<&'a str>,
    capabilities: BTreeSet<&'static str>,
    texts: BTreeSet<&'a str>,
}

impl<'a> Seen<'a> {
    fn look(
        &mut self,
        manifest: &Manifest,
        file: &Utf8Path,
        tokens: &[(u32, Token<'a>)],
        findings: &mut Vec<Finding>,
    ) {
        let declares = |name: &str| manifest.capabilities.iter().any(|it| it.as_str() == name);
        for (index, (line, token)) in tokens.iter().enumerate() {
            let name = match token {
                Token::Name(name) => *name,
                Token::Text(text) => {
                    self.texts.insert(text);
                    continue;
                }
                _ => continue,
            };
            let previous = index.checked_sub(1).map(|it| &tokens[it].1);
            // `t.Stop` and `t:Stop()`, but not `..Stop()`.
            let is_field = match previous {
                Some(Token::Sign(b'.')) => index < 2 || tokens[index - 2].1 != Token::Sign(b'.'),
                Some(Token::Sign(b':')) => true,
                _ => false,
            };
            if is_field || self.own.contains(name) {
                continue;
            }
            let mut wrong = |message| findings.push(error(file, Some(*line), message));
            if STATE_BAGS.contains(&name) {
                self.capabilities.extend(STATE_CAPABILITIES);
                if !STATE_CAPABILITIES.into_iter().any(declares) {
                    wrong(format!(
                        "`{name}` needs the capability `statebag.read` or `statebag.write`, which \
                         the manifest does not declare"
                    ));
                }
            }
            let needed = NEEDED_BY.binary_search_by(|(function, _)| (*function).cmp(name));
            if let Ok(found) = needed {
                let needed = capability::Capability::as_str(NEEDED_BY[found].1);
                self.capabilities.insert(needed);
                if !declares(needed) {
                    wrong(format!(
                        "`{name}` needs the capability `{needed}`, which the manifest does not \
                         declare"
                    ));
                }
            }
            if let Some(text) = only_argument_or_first(&tokens[index + 1..])
                && let Some(why) = argument(manifest, name, text)
            {
                wrong(why);
            }
        }
    }
}

/// The text a function is called with first, when the whole argument is one.
fn only_argument_or_first<'a>(after: &[(u32, Token<'a>)]) -> Option<&'a str> {
    match after {
        [(_, Token::Text(text)), ..] => Some(text),
        [
            (_, Token::Sign(b'(')),
            (_, Token::Text(text)),
            (_, Token::Sign(b',' | b')')),
            ..,
        ] => Some(text),
        _ => None,
    }
}

/// What is wrong with calling a function of the host with this name.
fn argument(manifest: &Manifest, function: &str, text: &str) -> Option<String> {
    let event = |direction: Option<Direction>| {
        let Some(declared) = manifest.events.iter().find(|it| it.name == text) else {
            return Some(format!("the manifest declares no net event `{text}`"));
        };
        let is_right = direction.is_none_or(|it| it == declared.direction);
        let declared = declared.direction.as_str();
        (!is_right).then(|| format!("`{text}` is declared {declared}"))
    };
    match function {
        "RegisterNetEvent" => event(None),
        "TriggerServerEvent" => event(Some(Direction::ClientToServer)),
        "TriggerClientEvent" => event(Some(Direction::ServerToClient)),
        "LoadResourceFile" => {
            let is_there = manifest.files.iter().any(|file| file == text);
            (!is_there).then(|| format!("`{text}` is not in the `files` of the manifest"))
        }
        "RegisterCommand" => {
            let is_there = manifest.commands.iter().any(|it| it.name == text);
            (!is_there).then(|| format!("the manifest declares no command `{text}`"))
        }
        "exports" => {
            let is_there = manifest.exports.iter().any(|it| it.name == text);
            (!is_there).then(|| format!("the manifest declares no export `{text}`"))
        }
        _ => None,
    }
}

/// What the manifest declares and no script has a use for, and what a server may refuse.
fn unused(manifest: &Manifest, seen: &Seen<'_>, findings: &mut Vec<Finding>) {
    let mut warn = |message| {
        findings.push(Finding {
            level: Level::Warning,
            file: MANIFEST_ENTRY_PATH.into(),
            line: None,
            message,
        });
    };
    for event in &manifest.events {
        if !seen.texts.contains(event.name.as_str()) {
            warn(format!("no script names the event `{}`", event.name));
        }
    }
    for capability in &manifest.capabilities {
        // A page needs it without any script.
        let is_page = capability.as_str() == "ui.page" && manifest.ui_page.is_some();
        if !is_page && !seen.capabilities.contains(capability.as_str()) {
            warn(format!("no script uses the capability `{capability}`"));
        }
    }
    for field in manifest.limits.above_defaults() {
        warn(format!(
            "[limits] {field} is above the default: a server needs `[resources] max_{field}` in \
             server.toml for it"
        ));
    }
}
