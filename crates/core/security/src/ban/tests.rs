use super::*;

const NOW: u64 = 1_800_000_000;

/// A folder of one test, removed at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sixm-bans-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("folder");
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("bans.toml")
    }

    fn load(&self) -> Bans {
        Bans::load(&self.file()).expect("a ban list")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ban(account: u128, expires_at: u64) -> Ban {
    Ban {
        account,
        reason: r#"said "no\never""#.to_owned(),
        banned_by: "console".to_owned(),
        banned_at: NOW,
        expires_at,
    }
}

#[test]
fn a_saved_list_reads_the_same() {
    let folder = Folder::new("round-trip");
    let bans = folder.load();
    assert!(bans.entries(NOW).is_empty(), "no file, nobody banned");
    let entries = [ban(3, 0), ban(u128::MAX, NOW + 60)];
    for entry in entries.clone() {
        bans.ban(entry).expect("banned");
    }
    bans.save(NOW).expect("saved");
    assert_eq!(folder.load().entries(NOW), entries);
}

#[test]
fn a_damaged_file_is_an_error_and_not_an_empty_list() {
    let folder = Folder::new("damaged");
    let bans = folder.load();
    bans.ban(ban(3, 0)).expect("banned");
    bans.save(NOW).expect("saved");
    let good = fs::read_to_string(folder.file()).expect("text");
    let last = good.lines().next_back().expect("a line");
    let long = "x".repeat(MAX_BAN_REASON + 1);
    for (text, why) in [
        (good[..good.len() - 25].to_owned(), "line"),
        (good.replace(last, ""), "missing field `expires_at`"),
        (good.replace("\"3\"", "\"three\""), "line 4: invalid digit"),
        (format!("{good}note = 1\n"), "unknown field `note`"),
        (good.clone() + &good, "twice"),
        (good.replace("said", &long), "at most 256 bytes"),
        (good.replace("said", "a\\nb"), "one line"),
    ] {
        fs::write(folder.file(), &text).expect("written");
        let Err(error) = Bans::load(&folder.file()) else {
            panic!("taken: {text}");
        };
        let error = error.to_string();
        assert!(
            error.contains("bans.toml") && error.contains(why),
            "{error}"
        );
        assert_eq!(fs::read_to_string(folder.file()).expect("text"), text);
    }
}

#[test]
fn a_ban_with_an_end_is_over_then_and_one_without_never_is() {
    let folder = Folder::new("expiry");
    let bans = folder.load();
    bans.ban(ban(1, NOW + 60)).expect("banned");
    bans.ban(ban(2, 0)).expect("banned");
    assert_eq!(bans.refuse(1, NOW + 59), Some(ban(1, NOW + 60)));
    assert_eq!(bans.refuse(1, NOW + 60), None);
    assert_eq!(bans.refuse(1, NOW), None, "dropped");
    assert_eq!(bans.refuse(2, u64::MAX), Some(ban(2, 0)));
    assert_eq!(bans.refuse(3, NOW), None);

    bans.ban(ban(4, NOW + 60)).expect("banned");
    bans.save(NOW + 60).expect("saved");
    assert_eq!(folder.load().entries(0), [ban(2, 0)]);
}

#[test]
fn unban_says_whether_there_was_a_ban() {
    let folder = Folder::new("unban");
    let bans = folder.load();
    bans.ban(ban(1, 0)).expect("banned");
    bans.ban(ban(2, NOW + 60)).expect("banned");
    assert!(bans.unban(1, "console", NOW));
    assert!(!bans.unban(1, "console", NOW));
    assert!(!bans.unban(2, "console", NOW + 60), "it was over");
}

#[test]
fn a_full_list_takes_no_more_but_changes_what_it_has() {
    let folder = Folder::new("full");
    let bans = folder.load();
    for account in 1..=MAX_BANS as u128 {
        bans.ban(ban(account, NOW + 60)).expect("room");
    }
    assert!(matches!(bans.ban(ban(0, 0)), Err(BanError::Full)));
    bans.ban(ban(1, 0)).expect("the same account");
    bans.save(NOW).expect("saved");
    assert_eq!(folder.load().entries(NOW).len(), MAX_BANS);

    // Those that are over make room.
    let later = Ban {
        banned_at: NOW + 60,
        ..ban(0, 0)
    };
    bans.ban(later).expect("room again");
    assert_eq!(bans.entries(0).len(), 2);
}

#[test]
fn a_save_that_breaks_off_leaves_the_old_file() {
    let folder = Folder::new("atomic");
    let bans = folder.load();
    bans.ban(ban(1, 0)).expect("banned");
    bans.save(NOW).expect("saved");
    // What a server that was killed in the middle leaves.
    let half = folder.0.join("bans.toml.new");
    fs::write(&half, "[[ban]]\nacc").expect("written");
    assert_eq!(folder.load().entries(NOW), [ban(1, 0)]);
    bans.ban(ban(2, 0)).expect("banned");
    bans.save(NOW).expect("saved over it");
    assert!(!half.exists());

    // A save that fails is tried again by the next one.
    let gone = Bans::load(&folder.0.join("no").join("bans.toml")).expect("nobody");
    gone.ban(ban(1, 0)).expect("banned");
    assert!(gone.save(NOW).is_err());
    fs::create_dir(folder.0.join("no")).expect("folder");
    gone.save(NOW).expect("saved");
    assert!(folder.0.join("no").join("bans.toml").exists());
}

#[test]
fn a_reason_is_one_short_line() {
    let folder = Folder::new("reason");
    let bans = folder.load();
    for reason in ["two\nlines".to_owned(), "x".repeat(MAX_BAN_REASON + 1)] {
        let refused = bans.ban(Ban {
            reason,
            ..ban(1, 0)
        });
        assert!(matches!(refused, Err(BanError::Reason)));
    }
    assert!(bans.entries(NOW).is_empty());
}
