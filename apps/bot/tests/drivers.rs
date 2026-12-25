//! Recording and replaying through the command line of the bot.

#[path = "drivers/scripts.rs"]
mod scripts;
#[path = "drivers/server.rs"]
mod server;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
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

/// Waits until no other test has bots that play. Several of them in real time on a machine with two
/// cores would only show how slow it is.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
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

fn json(path: &str) -> Value {
    let text = fs::read_to_string(path).expect("a file");
    serde_json::from_str(&text).expect("JSON")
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
    let _alone = alone();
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
    assert_eq!(field(&summary, "remote_max"), "2");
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
    // One a second, of two peds and a car from the second on.
    assert!((3..=4).contains(&hashes.lines().count()), "{hashes}");
    let last = hashes.lines().last().expect("a line");
    assert_eq!(last.split(' ').count(), 5, "{last}");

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
    // As load it will do.
    for name in ["cut", "capped"] {
        let file = dir.file(name);
        let (code, inexact, errors) = run(&["--replay", &file, "--allow-inexact"]);
        assert_eq!(code, Some(0), "{errors}");
        assert_eq!(field(&inexact, "inexact"), "true");
        let ticks = |of| field(of, "ticks").parse::<u64>().expect("a number");
        // The record that was cut may have been the last tick.
        let lost = ticks(&summary) - ticks(&inexact);
        assert!(
            lost <= u64::from(name == "cut"),
            "{name}: {lost} ticks lost"
        );
    }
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
    let out = dir.file("run");
    let (code, summary, errors) = run(&[
        "--scenario=join_leave",
        "--duration=1s",
        "--name=ann",
        "--server",
        &address,
        "--out",
        &out,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    // The other bot is there first, and sees all of it. The last time, the first one is forgotten.
    let visits: Vec<_> = (2..=22)
        .map(|session| match session {
            2 | 22 => format!("{session}:new"),
            _ => format!("{session}:resumed"),
        })
        .collect();
    let visits = visits.join(",");
    let joins = |session: u32| {
        let previous = (3..=21).contains(&session).then(|| session - 1);
        (session, previous)
    };
    assert_eq!(server.joins(), (1..=22).map(joins).collect::<Vec<_>>());
    let line = |name: &str| {
        let mut lines = summary.lines();
        lines.find(|line| line.starts_with(name)).expect("a line")
    };
    // The bot tells by the distances. After its first visit it is a metre from where new players start,
    // and a slow server may have it halfway: only the server knows then, which is asked above.
    let told = field(line("name=ann-1 "), "visits");
    let told = told.replacen("2:new,3:new,", "2:new,3:resumed,", 1);
    assert_eq!(told, visits);
    let watcher = line("name=ann-2 ");
    for name in ["players_joined", "players_left"] {
        assert_eq!(field(watcher, name), "21", "{watcher}");
    }

    let ann = json(&format!("{out}/ann-1/summary.json"));
    assert_eq!(ann["scenario"], "join_leave");
    assert_eq!(ann["inexact"], false);
    let sessions = ann["visits"].as_array().expect("an array");
    assert_eq!(sessions.len(), 21);
    for session in sessions {
        for latency in ["join_ms", "leave_ms"] {
            let ms = session[latency].as_u64();
            assert!(ms.is_some_and(|ms| ms < 2_000), "{latency}: {session}");
        }
    }

    // All connections are in one recording.
    let (code, replayed, errors) = run(&["--replay", &format!("{out}/ann-1/capture.sixmrec")]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(
        field(&replayed, "visits"),
        field(line("name=ann-1 "), "visits")
    );
    assert_eq!(field(&replayed, "ticks"), ann["ticks"].to_string());
}

#[test]
fn six_bots_play_the_exit_test() {
    let _alone = alone();
    let (server, dir) = (Server::start(), TempDir::new("d1"));
    let address = server.address.to_string();
    let out = dir.file("run");
    let (code, summary, errors) = run(&[
        "--scenario=d1",
        "--duration=22s",
        "--name=bot",
        "--server",
        &address,
        "--out",
        &out,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(summary.lines().count(), 6, "{summary}");
    // Six players, one of which came back.
    assert_eq!(server.joins().len(), 7);
    assert!(server.driven_m() > 10.0, "{} m", server.driven_m());
    let bots: Vec<_> = (1..=6)
        .map(|bot| json(&format!("{out}/bot-{bot}/summary.json")))
        .collect();
    // On a slow machine a bot can be silent for so long that the server simulates its ped for a while,
    // and gives it no seat.
    let was_silent = bots.iter().any(|bot| bot["take_backs"] != 0);
    for (index, bot) in bots.iter().enumerate() {
        let link = [&bot["rtt_ms"], &bot["loss"], &bot["inexact"]].map(ToString::to_string);
        assert_eq!(link, ["100", "0.01", "false"]);
        // One who gets in while the car goes over to its driver is told to ask again (networking.md
        // §7.2). That takes a round trip, and longer when the first update of the driver is lost.
        let asked_early = index == 1 && bot["seat_denials"].as_u64() <= Some(2);
        let is_fair = bot["seat_denials"] == 0 || asked_early || was_silent;
        assert!(is_fair, "{summary}\n{}", story(&out, index + 1));
        // They came at different times, and left together.
        assert_eq!(bot["weather"], server::WEATHER);
        let minute = |bot: &Value| bot["minute_of_day"].as_i64().expect("a minute");
        let apart = minute(bot) - minute(&bots[0]);
        assert!(apart.abs() <= 1, "{apart} minutes");
        assert!((620..640).contains(&minute(bot)), "{}", minute(bot));
        // The other five, and the car.
        let remote = &bot["remote_max"];
        assert!(
            *remote == 6,
            "{remote}: {summary}\n{}",
            story(&out, index + 1)
        );
        assert_eq!(bot["metrics"]["sixm_client_record_dropped_total"], 0);
        let snapshots = &bot["metrics"]["sixm_client_snapshot_bytes"];
        assert!(snapshots["count"].as_u64() > Some(200), "{snapshots}");
        // Seven others and three cars make 133 bytes at most, and a first one has no baseline.
        assert!(snapshots["p50"].as_u64() <= Some(150), "{snapshots}");
        // Of the last second, in which a slow machine may do little, or catch up with several.
        let received = bot["metrics"]["sixm_client_net_rx_bytes_per_s"].as_i64();
        assert!(
            (1..20_000).contains(&received.expect("a rate")),
            "{received:?}"
        );
    }
    for (index, bot) in bots.iter().enumerate() {
        let rides = bot["rides"].as_u64().expect("a number");
        assert_eq!(rides > 0, index < 2, "bot {index}: {rides}");
    }
    assert_eq!(bots[5]["visits"].as_array().map(Vec::len), Some(2));
    let metrics = fs::read_to_string(format!("{out}/bot-1/metrics.jsonl")).expect("a file");
    assert!(metrics.lines().count() >= 4, "{metrics}");
    for file in ["bot-6/owner-2.plog", "bot-1/observer.plog"] {
        assert!(fs::exists(format!("{out}/{file}")).expect("readable"));
    }

    // The driver says the same again: it goes by what it recorded, and by nothing else.
    let (code, _, errors) = run(&["--replay", &format!("{out}/bot-1/capture.sixmrec")]);
    assert_eq!(code, Some(0), "{errors}");
}

/// What a bot saw, and when: a failure on a machine of the CI leaves nothing else.
fn story(out: &str, bot: usize) -> String {
    let replay = Command::new(env!("CARGO_BIN_EXE_sixm-bot"))
        .args(["--replay", &format!("{out}/bot-{bot}/capture.sixmrec")])
        .env("SIXM_LOG_CONSOLE", "1")
        .output();
    let output = replay.expect("the bot starts");
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
}

/// Whether a bot stayed for as long as it was asked to. A slow machine ends its last tick late.
fn stayed(bot: &Value, asked: f64) -> bool {
    let lasted = bot["duration_s"].as_f64();
    lasted.is_some_and(|it| (asked..asked + 1.0).contains(&it))
}

/// A flood lasts for 20 s before the server ends it.
#[test]
fn modified_clients_do_no_harm() {
    let _alone = alone();
    let (server, dir) = (Server::start(), TempDir::new("cheats"));
    let address = server.address.to_string();
    let out = dir.file("run");
    let (code, summary, errors) = run(&[
        "--scenario=cheats",
        "--duration=25s",
        "--name=bot",
        "--server",
        &address,
        "--out",
        &out,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(summary.lines().count(), 4, "{summary}");
    let [honest, flood, replay, leap] =
        [1, 2, 3, 4].map(|bot| json(&format!("{out}/bot-{bot}/summary.json")));

    let ended = flood["ended"].as_str().expect("its session was ended");
    assert!(ended.contains("0x22"), "{ended}");
    let lasted = flood["duration_s"].as_f64().expect("a number");
    // One offence a second, and on a slow machine an update that came late now and then.
    assert!((14.0..24.0).contains(&lasted), "{lasted} s: {flood}");
    assert!(flood["cheats"].as_u64() > Some(15_000), "{flood}");

    // An old update is no news, and no offence either.
    assert!(replay["cheats"].as_u64() > Some(600), "{replay}");
    for (index, bot) in [(1, &honest), (3, &replay)] {
        assert!(stayed(bot, 25.0), "{bot}");
        // On a slow machine it can be silent for too long, which is no fault of the others.
        assert_eq!(bot["take_backs"], bot["silences"], "{bot}");
        assert!(
            bot["corrections"] == 0 || bot["silences"] != 0,
            "{bot}\n{}",
            story(&out, index)
        );
    }
    // It loses its ped each time, and gets it back after the first one only. If it falls silent in
    // that moment, that is the reason.
    let count = |name: &str| leap[name].as_u64().expect("a number");
    let caught = count("take_backs") - count("silences");
    assert_eq!(count("cheats"), 2, "{leap}");
    assert!(count("take_backs") >= 2 && caught <= 2, "{leap}");
    assert!(caught == 2 || count("silences") > 0, "{leap}");
}

/// Bots 1 and 2 use all they may. What the others do costs them their session, and nobody else.
#[test]
fn net_events_have_a_rate_and_a_schema() {
    let _alone = alone();
    let (server, dir) = (Server::start(), TempDir::new("events"));
    let address = server.address.to_string();
    let out = dir.file("run");
    let (code, summary, errors) = run(&[
        "--scenario=events",
        "--duration=8s",
        "--name=bot",
        "--server",
        &address,
        "--out",
        &out,
    ]);
    assert_eq!(code, Some(0), "{errors}");
    assert_eq!(summary.lines().count(), 4, "{summary}");
    let [ann, bob, flood, fuzz] =
        [1, 2, 3, 4].map(|bot| json(&format!("{out}/bot-{bot}/summary.json")));

    for bot in [&ann, &bob] {
        assert!(stayed(bot, 8.0), "{bot}");
        let [sent, echoed] = ["events_out", "events_in"].map(|name| bot[name].as_u64());
        let (sent, echoed) = (sent.expect("a count"), echoed.expect("a count"));
        // 64 in a second. A busy machine makes the run a little longer, and holds up what comes back.
        let in_seconds = |seconds: f64| (seconds * 64.0).ceil() as u64;
        let most = in_seconds(bot["duration_s"].as_f64().expect("a time"));
        assert!((400..=most).contains(&sent), "{bot}");
        // The last ones were still on their way.
        let held_up = in_seconds(bot["jitter_max_us"].as_f64().expect("a time") / 1e6);
        assert!(
            (sent.saturating_sub(32 + held_up)..=sent).contains(&echoed),
            "{bot}"
        );
    }
    for (bot, reason) in [
        (&flood, "too many net events"),
        (&fuzz, "event schema violations"),
    ] {
        let ended = bot["ended"].as_str().expect("its session was ended");
        assert!(ended.contains("0x22") && ended.contains(reason), "{ended}");
        assert!(bot["duration_s"].as_f64() < Some(4.0), "{bot}");
    }
}

#[test]
fn the_ninth_player_is_refused_and_changes_nothing() {
    let _alone = alone();
    let server = Server::start();
    let address = server.address.to_string();
    let bots: Vec<_> = (0..PLACES)
        .map(|_| start(&["--server", &address, "--duration=5s"]))
        .collect();
    while server.peds() < PLACES {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (code, _, errors) = run(&["--server", &address]);
    assert_eq!(code, Some(1));
    let refused = "refused with Reject 0x11, CONNECTION_CLOSE 0x11: SixM server is full. Server \
                   limit: 8.";
    assert!(errors.contains(refused), "{errors}");
    assert_eq!((server.joins().len(), server.peds()), (PLACES, PLACES));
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
        "vehicle_roundtrip",
        "--allow-inexact",
    ] {
        assert!(help.contains(flag), "{flag} in {help}");
    }
    let (code, _, errors) = run(&["--rewind"]);
    assert_eq!(code, Some(2));
    assert!(errors.contains("unknown argument: --rewind"), "{errors}");
    assert!(errors.contains("usage: sixm-bot"), "{errors}");
}
