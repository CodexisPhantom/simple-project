//! The ban list of a server: whom its operator does not let in (services.md §4.1, ADR-0034).
//!
//! It is a file on the computer of the operator and never leaves it. It holds accounts: a name is
//! chosen by the player, so a ban on one would keep nobody out.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use serde::{Deserialize, Deserializer};
use thiserror::Error;

use sixm_telemetry::SystemClock;

use crate::audit::{AuditEmitter, AuditKind, AuditRecord, AuditSubject};
use crate::private_file;

/// Entries of a ban list.
pub const MAX_BANS: usize = 10_000;
/// Bytes of a reason: it goes to the player in one message.
pub const MAX_BAN_REASON: usize = 256;

/// One entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ban {
    /// The account that the ticket of the player names.
    #[serde(deserialize_with = "decimal")]
    pub account: u128,
    /// One line, which the player is shown.
    pub reason: String,
    /// `console`, or the resource whose script did it.
    pub banned_by: String,
    /// Unix seconds.
    pub banned_at: u64,
    /// Unix seconds, 0 for a ban without an end.
    pub expires_at: u64,
}

impl Ban {
    fn is_over(&self, now: u64) -> bool {
        self.expires_at != 0 && self.expires_at <= now
    }
}

/// TOML has no numbers that large.
fn decimal<'de, D: Deserializer<'de>>(from: D) -> Result<u128, D::Error> {
    let text = String::deserialize(from)?;
    text.parse().map_err(serde::de::Error::custom)
}

/// Why there is no ban list, or no such entry.
#[derive(Debug, Error)]
pub enum BanError {
    /// The file is there and cannot be read.
    #[error("{}: {error}", path.display())]
    Unreadable {
        /// The ban list.
        path: PathBuf,
        /// What the system says.
        error: io::Error,
    },
    /// The file is no ban list. It is not taken for an empty one: everybody would be let in.
    #[error("{} is damaged: {why}", path.display())]
    Damaged {
        /// The ban list.
        path: PathBuf,
        /// What is wrong, and where.
        why: String,
    },
    /// The reason is too long, or more than one line.
    #[error("a reason is one line of at most {MAX_BAN_REASON} bytes")]
    Reason,
    /// There are [`MAX_BANS`] entries.
    #[error("the ban list is full: it holds {MAX_BANS} entries")]
    Full,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    ban: Vec<Ban>,
}

struct List {
    bans: BTreeMap<u128, Ban>,
    is_saved: bool,
    refusals: AuditEmitter,
}

struct Shared {
    path: PathBuf,
    list: Mutex<List>,
    /// Held while the file is written, so that an older list never follows a newer one.
    writing: Mutex<()>,
}

/// The ban list of a server that runs. The clones are one list.
///
/// A change counts at once, and is only in the file after [`save`](Self::save).
#[derive(Clone)]
pub struct Bans(Arc<Shared>);

impl Bans {
    /// Reads the list at `path`. Without a file nobody is banned.
    pub fn load(path: &Path) -> Result<Self, BanError> {
        let path = path.to_owned();
        let bans = match fs::read_to_string(&path) {
            Ok(text) => match parse(&text) {
                Ok(bans) => bans,
                Err(why) => return Err(BanError::Damaged { path, why }),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(BanError::Unreadable { path, error }),
        };
        Ok(Self(Arc::new(Shared {
            path,
            list: Mutex::new(List {
                bans,
                is_saved: true,
                refusals: AuditEmitter::new(Arc::new(SystemClock)),
            }),
            writing: Mutex::new(()),
        })))
    }

    /// Every change is one step, so a panic elsewhere leaves nothing half done.
    fn list(&self) -> MutexGuard<'_, List> {
        self.0.list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `ban`, in place of an older one of the same account. Whoever is on the server stays.
    pub fn ban(&self, ban: Ban) -> Result<(), BanError> {
        check_reason(&ban.reason)?;
        let mut list = self.list();
        if !list.bans.contains_key(&ban.account) && list.bans.len() >= MAX_BANS {
            list.bans.retain(|_, it| !it.is_over(ban.banned_at));
            if list.bans.len() >= MAX_BANS {
                return Err(BanError::Full);
            }
        }
        tracing::info!(
            account = ban.account,
            by = ban.banned_by,
            expires_at = ban.expires_at,
            "account banned"
        );
        list.bans.insert(ban.account, ban);
        list.is_saved = false;
        Ok(())
    }

    /// Lets `account` in again. Returns whether it was banned at `now`.
    pub fn unban(&self, account: u128, by: &str, now: u64) -> bool {
        let mut list = self.list();
        let Some(ban) = list.bans.remove(&account) else {
            return false;
        };
        list.is_saved = false;
        let was_banned = !ban.is_over(now);
        if was_banned {
            tracing::info!(account, by, "account no longer banned");
        }
        was_banned
    }

    /// The entries that count at `now`, by account.
    pub fn entries(&self, now: u64) -> Vec<Ban> {
        let list = self.list();
        let bans = list.bans.values().filter(|it| !it.is_over(now));
        bans.cloned().collect()
    }

    /// The ban that keeps `account` out at `now`. One that is over is dropped.
    pub(crate) fn refuse(&self, account: u128, now: u64) -> Option<Ban> {
        let mut list = self.list();
        let ban = list.bans.get(&account)?.clone();
        if ban.is_over(now) {
            list.bans.remove(&account);
            return None;
        }
        let subject = AuditSubject::Account(account);
        let record = AuditRecord::new(AuditKind::Banned, subject, None, "refused");
        if let Some(record) = list.refusals.emit(record) {
            let (expires_at, count) = (ban.expires_at, record.count);
            tracing::warn!(account, expires_at, count, "a banned account is refused");
        }
        Some(ban)
    }

    /// Writes what changed since the last time, without the entries that are over at `now`.
    ///
    /// It waits for the disk, so not in a tick.
    pub fn save(&self, now: u64) -> io::Result<()> {
        let _writing = self.0.writing.lock();
        let text = {
            let mut list = self.list();
            if list.is_saved {
                return Ok(());
            }
            list.bans.retain(|_, it| !it.is_over(now));
            list.is_saved = true;
            render(list.bans.values())
        };
        let saved = private_file::save(&self.0.path, &text);
        if saved.is_err() {
            self.list().is_saved = false;
        }
        saved
    }
}

fn check_reason(reason: &str) -> Result<(), BanError> {
    if reason.len() > MAX_BAN_REASON || reason.chars().any(char::is_control) {
        return Err(BanError::Reason);
    }
    Ok(())
}

/// The error names a line and quotes nothing of it.
fn parse(text: &str) -> Result<BTreeMap<u128, Ban>, String> {
    let file: File = toml::from_str(text).map_err(|error| {
        let at = error.span().map_or(0, |span| span.start);
        let before = text.as_bytes().iter().take(at);
        let line = before.filter(|&&byte| byte == b'\n').count() + 1;
        format!("line {line}: {}", error.message())
    })?;
    if file.ban.len() > MAX_BANS {
        return Err(BanError::Full.to_string());
    }
    let mut bans = BTreeMap::new();
    for ban in file.ban {
        let account = ban.account;
        check_reason(&ban.reason).map_err(|error| format!("account {account}: {error}"))?;
        if bans.insert(account, ban).is_some() {
            return Err(format!("account {account} is in it twice"));
        }
    }
    Ok(bans)
}

fn render<'a>(bans: impl Iterator<Item = &'a Ban>) -> String {
    let mut text =
        "# Who may not join this server. The server writes this file: change it with ban \
                    and unban, or while it is stopped.\n"
            .to_owned();
    for ban in bans {
        let Ban {
            account,
            reason,
            banned_by,
            banned_at,
            expires_at,
        } = ban;
        // Neither text has a control character, so these two are all there is to escape.
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        let (reason, banned_by) = (quoted(reason), quoted(banned_by));
        let _ = write!(
            text,
            "\n[[ban]]\naccount = \"{account}\"\nreason = \"{reason}\"\n\
             banned_by = \"{banned_by}\"\nbanned_at = {banned_at}\nexpires_at = {expires_at}\n"
        );
    }
    text
}

#[cfg(test)]
mod tests;
