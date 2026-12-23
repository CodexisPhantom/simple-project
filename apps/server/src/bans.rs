//! The ban list of this server for its operator and for scripts (services.md §4.1).
//!
//! The list itself and who it keeps out are in `sixm_security::ban`.

use std::io;

use sixm_common::logging::utc_minute;
use sixm_scripting::api::BanDuration;
use sixm_security::{Ban, Bans};
use sixm_telemetry::console::Session;
use sixm_telemetry::{Clock, Console, SystemClock};

use crate::api::{Api, Seen};

/// Beside `server.cfg`.
pub const FILE: &str = "bans.toml";
/// Why a player without an account cannot be banned.
pub const NO_ACCOUNTS: &str =
    "only a server with a license can ban, since a name is easily changed";

/// Who did it, when it was typed.
const CONSOLE: &str = "console";
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

pub fn unix_now() -> u64 {
    let seconds = SystemClock.unix_ms() / 1000;
    seconds.try_into().unwrap_or_default()
}

/// How many seconds a script means, `None` for a ban without an end.
pub fn lasting(duration: BanDuration) -> Option<u64> {
    match duration {
        BanDuration::Hour => Some(HOUR),
        BanDuration::Day => Some(DAY),
        BanDuration::Week => Some(WEEK),
        BanDuration::Month => Some(30 * DAY),
        BanDuration::Permanent => None,
    }
}

/// A ban of `account` from now on.
pub fn entry(account: u128, seconds: Option<u64>, reason: &str, by: &str) -> Ban {
    let banned_at = unix_now();
    Ban {
        account,
        reason: reason.to_owned(),
        banned_by: by.to_owned(),
        banned_at,
        expires_at: seconds.map_or(0, |seconds| banned_at + seconds),
    }
}

/// Writes the list, and logs when that fails. The ban counts until the server stops all the same.
pub fn save(bans: &Bans) {
    if let Err(error) = bans.save(unix_now()) {
        tracing::error!(%error, "the ban list is not saved");
    }
}

/// The same on a thread of its own, for a tick, which cannot wait for the disk.
pub fn save_soon(bans: &Bans) {
    let bans = bans.clone();
    let thread = std::thread::Builder::new().name("sixm-bans".to_owned());
    if let Err(error) = thread.spawn(move || save(&bans)) {
        tracing::error!(%error, "the ban list is saved when the server stops");
    }
}

/// Adds `ban`, `unban` and `banlist`.
pub fn commands(console: Console, api: Api) -> Console {
    let (to_unban, to_list) = (api.clone(), api.clone());
    console
        .command(
            "ban",
            "<player number | name | account> [30m|12h|7d|4w|permanent] [reason]: keeps an account \
             out, and does not kick it",
            move |words, session| session.print(&ban(&api, words)),
        )
        .command(
            "unban",
            "<player number | name | account>: lets an account in again",
            move |words, session| session.print(&unban(&to_unban, words)),
        )
        .command("banlist", ": who is banned", move |_, session| {
            list(&to_list, session)
        })
}

fn ban(api: &Api, words: &[&str]) -> String {
    let [who, rest @ ..] = words else {
        return "expected who to ban: a player number, a name or an account".to_owned();
    };
    let (seconds, reason) = match rest.split_first() {
        Some((word, reason)) => match parse_duration(word) {
            Some(Ok(seconds)) => (seconds, reason),
            Some(Err(why)) => return why,
            None => (None, rest),
        },
        None => (None, rest),
    };
    let account = match find(who, &api.seen()) {
        Ok(account) => account,
        Err(why) => return why,
    };
    let reason = match reason {
        [] => "none given".to_owned(),
        words => words.join(" "),
    };
    let ban = entry(account, seconds, &reason, CONSOLE);
    let until = until(ban.expires_at);
    if let Err(error) = api.bans().ban(ban) {
        return error.to_string();
    }
    format!("banned {account} {until}{}", saved(api.bans()))
}

fn unban(api: &Api, words: &[&str]) -> String {
    let [who] = words else {
        return "expected one player number, name or account".to_owned();
    };
    match find(who, &api.seen()) {
        Ok(account) if api.bans().unban(account, CONSOLE, unix_now()) => {
            format!("{account} may join again{}", saved(api.bans()))
        }
        Ok(account) => format!("{account} is not banned"),
        Err(why) => why,
    }
}

fn list(api: &Api, session: &mut Session<'_>) -> io::Result<()> {
    let bans = api.bans().entries(unix_now());
    if bans.is_empty() {
        return session.print("nobody is banned");
    }
    let lines = bans.iter().map(|ban| {
        let (account, by, reason) = (ban.account, &ban.banned_by, &ban.reason);
        let (since, until) = (utc_minute(ban.banned_at), until(ban.expires_at));
        format!("{account} {until}, by {by} on {since}: {reason}\n")
    });
    session.print(&lines.collect::<String>())
}

fn until(expires_at: u64) -> String {
    match expires_at {
        0 => "for good".to_owned(),
        end => format!("until {}", utc_minute(end)),
    }
}

/// Saves the list, and returns what the operator has to know about that.
fn saved(bans: &Bans) -> String {
    match bans.save(unix_now()) {
        Ok(()) => String::new(),
        Err(error) => format!(", but only until the server stops: {FILE} is not saved: {error}"),
    }
}

/// `None` for a word that is no duration, so the reason starts there. `Ok(None)` has no end.
fn parse_duration(word: &str) -> Option<Result<Option<u64>, String>> {
    if word == "permanent" {
        return Some(Ok(None));
    }
    if !word.starts_with(|first: char| first.is_ascii_digit()) {
        return None;
    }
    let parsed = word.char_indices().next_back().and_then(|(at, unit)| {
        let unit = match unit {
            'm' => MINUTE,
            'h' => HOUR,
            'd' => DAY,
            'w' => WEEK,
            _ => return None,
        };
        let many: u32 = word[..at].parse().ok()?;
        (many > 0).then(|| u64::from(many) * unit)
    });
    // A slip must not become a ban for good with an odd reason.
    let wrong = || format!("`{word}` is no duration such as 30m, 12h, 7d, 4w or permanent");
    Some(parsed.map(Some).ok_or_else(wrong))
}

/// The account that `who` means. A number that fits is the number of a player, as the log has it:
/// accounts are far larger.
fn find(who: &str, seen: &[Seen]) -> Result<u128, String> {
    if let Ok(account) = who.parse::<u128>()
        && account > u128::from(u32::MAX)
    {
        return Ok(account);
    }
    let is_meant = |it: &&Seen| match who.parse::<u32>() {
        Ok(session) => it.session.0 == session,
        Err(_) => it.name == who,
    };
    let mut meant: Vec<&Seen> = seen.iter().filter(is_meant).collect();
    let Some(first) = meant.first() else {
        return Err(format!("no player {who} is or was here"));
    };
    let account = first.account;
    // One who came back is there more than once.
    meant.retain(|it| it.account != account);
    if !meant.is_empty() {
        return Err(format!(
            "{who} is the name of more than one player: use a number"
        ));
    }
    account.ok_or_else(|| format!("{who} has no account: {NO_ACCOUNTS}"))
}

#[cfg(test)]
mod tests {
    use sixm_common::SessionId;

    use super::{DAY, HOUR, find, parse_duration};
    use crate::api::Seen;

    const ANN: u128 = u128::MAX - 1;

    fn seen(session: u32, name: &str, account: Option<u128>) -> Seen {
        Seen {
            session: SessionId(session),
            name: name.to_owned(),
            account,
        }
    }

    #[test]
    fn a_slip_in_a_duration_is_no_ban_for_good() {
        assert_eq!(parse_duration("12h"), Some(Ok(Some(12 * HOUR))));
        assert_eq!(parse_duration("7d"), Some(Ok(Some(7 * DAY))));
        assert_eq!(parse_duration("permanent"), Some(Ok(None)));
        assert_eq!(parse_duration("griefing"), None);
        for slip in ["12", "2x", "0d", "1é", "99999999999w"] {
            assert!(matches!(parse_duration(slip), Some(Err(_))), "{slip}");
        }
    }

    #[test]
    fn a_name_means_one_account_or_nobody() {
        let players = [
            seen(4, "ann", Some(ANN)),
            seen(1, "ann", Some(ANN)),
            seen(2, "bob", Some(8)),
            seen(3, "bob", Some(9)),
            seen(5, "eve", None),
        ];
        assert_eq!(find("ann", &players), Ok(ANN));
        assert_eq!(find("2", &players), Ok(8));
        assert_eq!(find(&ANN.to_string(), &[]), Ok(ANN));
        for (who, why) in [
            ("bob", "more than one"),
            ("eve", "no account"),
            ("5", "no account"),
            ("an", "is or was here"),
            ("9", "is or was here"),
        ] {
            let error = find(who, &players).expect_err(who);
            assert!(error.contains(why), "{who}: {error}");
        }
    }
}
