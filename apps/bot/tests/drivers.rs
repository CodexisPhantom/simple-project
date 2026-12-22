//! Recording and replaying through the command line of the bot.

#[path = "drivers/server.rs"]
mod server;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

use sixm_net::record::format::{FRAME_HEADER_BYTES, HEADER_BYTES};
use sixm_net::record::{CaptureRole, RecordKind, RecordReader};

use server::{PLACES, Server};

/// A directory of its own, removed at the end.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = format!("sixm-bot-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        fs::create_dir_all(&dir).expect("a directory");
        Self(dir)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn start(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_sixm-bot"))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the bot starts")
}

/// The end of a bot: its exit code, its summary and its errors.
fn end(bot: Child) -> (Option<i32>, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = bot.wait_with_output().expect("the bot ends");
    let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
    (status.code(), text(stdout), text(stderr))
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    end(start(args))
}

/// The value of `name` in a summary.
fn field<'a>(summary: &'a str, name: &str) -> &'a str {
    let summary = summary.lines().last().unwrap_or_default();
    let mut fields = summary.split(' ').filter_map(|field| field.split_once('='));
    let field = fields.find(|(key, _)| *key == name);
    field.unwrap_or_else(|| panic!("no {name} in {summary}")).1
}

/// Where the payload of the last outbound datagram is in a recording.
fn last_update(recording: &[u8]) -> usize {
    let (mut at, mut last) = (HEADER_BYTES, None);
    while at < recording.len() {
        let payload = at + FRAME_HEADER_BYTES;
        if recording[at] == RecordKind::DatagramOut as u8 {
            last = Some(payload);
        }
        let len = u16::from_le_bytes([recording[at + 2], recording[at + 3]]);
        at = payload + usize::from(len);
    }
    last.expect("the bot said something")
}

#[test]
fn a_recorded_walk_is_the_same_when_it_is_replayed() {
    let (server, dir) = (Server::start(), TempDir::new("walk"));
    let address = server.address.to_string();
    let file = dir.file("out.sixmrec");
    let other = start(&["--server", &address, "--duration=5s"]);
    let (code, summary, errors) = run(&[
        "--record",
        &file,
        "--scenario=walk",
        "--duration=4s",
        "--name=ann",
        // What the link loses must not count as a difference.
        "--rtt-ms=60",
        "--loss=0.1",
        "--seed=73",
        "--server",
        &address,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(end(other).0, Some(0));
    let recorded = fs::read(&file).expect("a recording");
    assert_eq!(field(&summary, "record_bytes"), recorded.len().to_string());
    assert_eq!(field(&summary, "records_dropped"), "0");
    assert_ne!(field(&summary, "records_written"), "0");
    assert_eq!(field(&summary, "remote_max"), "1");
    for (name, value) in [("rtt_ms", "60"), ("loss", "0.1"), ("seed", "73")] {
        assert_eq!(field(&summary, name), value);
    }
    let reader = RecordReader::open(file.as_ref()).expect("a valid header");
    assert_eq!(reader.header().role, CaptureRole::Client);
    assert_eq!(reader.header().label, "scenario=walk name=ann");

    let (code, first, errors) = run(&["--replay", &file]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(field(&first, "divergences"), "0");
    for name in ["ticks", "datagrams_in", "datagrams_out", "time_syncs"] {
        assert_eq!(field(&first, name), field(&summary, name), "{name}");
    }
    let digest = field(&first, "digest").to_owned();
    let hashes = fs::read_to_string(&digest).expect("a digest");
    // One a second, of two peds from the second on.
    assert!((3..=4).contains(&hashes.lines().count()), "{hashes}");
    let last = hashes.lines().last().expect("a line");
    assert_eq!(last.split(' ').count(), 4, "{last}");

    assert_eq!(run(&["--replay", &file]), (Some(0), first, errors));
    assert_eq!(fs::read_to_string(&digest).expect("a digest"), hashes);

    // What the bot would do otherwise is found, and so is every file that cannot tell.
    let changed = |name: &str, change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = recorded.clone();
        change(&mut bytes);
        let file = dir.file(name);
        fs::write(&file, bytes).expect("written");
        let (code, _, errors) = run(&["--replay", &file]);
        (code, errors)
    };
    let refused = |(code, errors): (Option<i32>, String), expected, why: &str| {
        assert_eq!(code, Some(expected), "{errors}");
        assert!(errors.contains(why), "{errors}");
    };
    let update = last_update(&recorded);
    refused(
        changed("differs", &|bytes| bytes[update + 3] ^= 1),
        1,
        "DatagramOut: byte 3 differs",
    );
    refused(
        changed("format", &|bytes| bytes[8] += 1),
        3,
        "record format 2, this build reads 1",
    );
    refused(
        changed("protocol", &|bytes| bytes[12] += 1),
        4,
        "re-record with a build at protocol",
    );
    refused(
        changed("cut", &|bytes| bytes.truncate(recorded.len() - 1)),
        1,
        "cut short at byte",
    );
    refused(
        changed("capped", &|bytes| bytes[10] |= 1),
        1,
        "the recording is incomplete",
    );
    refused(
        changed("label", &|bytes| bytes[64] = b'S'),
        1,
        "not a recording of a bot",
    );
}

/// Takes as long as the server remembers a player, and a little more.
#[test]
fn a_player_is_known_again_for_thirty_seconds() {
    let (server, dir) = (Server::start(), TempDir::new("join-leave"));
    let address = server.address.to_string();
    let file = dir.file("out.sixmrec");
    let witness = start(&["--server", &address, "--duration=50s"]);
    while server.joins().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (code, summary, errors) = run(&[
        "--scenario=join_leave",
        "--duration=2s",
        "--server",
        &address,
        "--record",
        &file,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(field(&summary, "visits"), "2:new,3:resumed,4:new");
    // Without the 40 s it was away. A slow machine takes a little longer to leave.
    let lasted = field(&summary, "duration_s").parse::<f32>();
    let lasted = lasted.expect("a number");
    assert!((6.0..7.0).contains(&lasted), "{lasted} s");
    assert_eq!(
        server.joins(),
        [(1, None), (2, None), (3, Some(2)), (4, None)]
    );

    // Three connections in one recording.
    let (code, replayed, errors) = run(&["--replay", &file]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(field(&replayed, "visits"), "2:new,3:resumed,4:new");
    assert_eq!(field(&replayed, "ticks"), field(&summary, "ticks"));

    let (code, seen, errors) = end(witness);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(field(&seen, "players_joined"), "3");
    assert_eq!(field(&seen, "players_left"), "3");
}

#[test]
fn the_ninth_player_is_refused_and_changes_nothing() {
    let server = Server::start();
    let address = server.address.to_string();
    let bots: Vec<_> = (0..PLACES)
        .map(|_| start(&["--server", &address, "--duration=5s"]))
        .collect();
    while server.entities() < PLACES {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (code, _, errors) = run(&["--server", &address]);
    assert_eq!(code, Some(1));
    let refused = "refused with Reject 0x11, CONNECTION_CLOSE 0x11: SixM server is full. Server \
                   limit: 8.";
    assert!(errors.contains(refused), "{errors}");
    assert_eq!((server.joins().len(), server.entities()), (PLACES, PLACES));
    for bot in bots {
        let (code, _, errors) = end(bot);
        assert_eq!(code, Some(0), "{errors}");
    }
}

#[test]
fn a_bot_that_speaks_another_protocol_is_told_so() {
    let server = Server::start();
    let address = server.address.to_string();
    let (code, _, errors) = run(&["--server", &address, "--protocol=0.9", "--rtt-ms=20"]);
    assert_eq!(code, Some(1));
    for part in [
        "refused with Reject 0x10, CONNECTION_CLOSE 0x10: SixM protocol mismatch: server speaks ",
        "this client speaks 0.9 ",
    ] {
        assert!(errors.contains(part), "{errors}");
    }
    assert_eq!(server.joins(), []);
}

#[test]
fn the_command_line_explains_itself() {
    let (code, help, _) = run(&["--help"]);
    assert_eq!(code, Some(0));
    for flag in [
        "--record ",
        "--record-max-mb",
        "in MB",
        "--replay ",
        "join_leave",
    ] {
        assert!(help.contains(flag), "{flag} in {help}");
    }
    let (code, _, errors) = run(&["--rewind"]);
    assert_eq!(code, Some(2));
    assert!(errors.contains("unknown argument: --rewind"), "{errors}");
    assert!(errors.contains("usage: sixm-bot"), "{errors}");
}
