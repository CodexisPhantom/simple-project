//! A committed recording, replayed against its golden digest (observability.md §7.5).
//!
//! `golden/walk.sixmrec` is 10 s of a bot that walks and sees another one walk, at 100 ms RTT and
//! 1 % loss. It is of one protocol version: a change of that needs a new recording. With a server
//! in developer mode on `<addr>`:
//!
//! ```text
//! sixm-bot --server <addr> --scenario walk --duration 13s --name other &
//! sleep 1
//! sixm-bot --server <addr> --scenario walk --duration 10s --name golden --rtt-ms 100 --loss 0.01 \
//!   --seed 70 --record apps/bot/tests/golden/walk.sixmrec
//! sixm-bot --replay apps/bot/tests/golden/walk.sixmrec
//! ```

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use sixm_world::first_divergence;

const RECORDING: &[u8] = include_bytes!("golden/walk.sixmrec");
const GOLDEN: &str = include_str!("golden/walk.sixmrec.digest");

/// Replays the recording in a process of its own, and gives the digest.
fn replay(name: &str) -> (PathBuf, String) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&dir).expect("a directory");
    let recording = dir.join("walk.sixmrec");
    let digest = dir.join("walk.sixmrec.digest");
    fs::write(&recording, RECORDING).expect("written");
    let replayed = Command::new(env!("CARGO_BIN_EXE_sixm-bot"))
        .arg("--replay")
        .arg(&recording)
        .output()
        .expect("the bot starts");
    assert!(
        replayed.status.success(),
        "the bot does not do what it did: {}\nIf this change is meant, make a new recording as the \
         module doc says",
        String::from_utf8_lossy(&replayed.stderr)
    );
    let hashes = fs::read_to_string(&digest).expect("a digest");
    (digest, hashes)
}

#[test]
fn two_replays_give_the_golden_digest() {
    let ((digest, first), (_, second)) = (replay("golden-1"), replay("golden-2"));
    assert_eq!(first_divergence(&first, &second), None);
    // Of the ped of the bot and of the one it sees.
    let last = first.lines().last().expect("a line");
    assert_eq!(last.split(' ').count(), 4, "{last}");
    if let Some(divergence) = first_divergence(GOLDEN, &first) {
        panic!(
            "{divergence}. If this change is meant, copy {} over the one in tests/golden",
            digest.display()
        );
    }
}
