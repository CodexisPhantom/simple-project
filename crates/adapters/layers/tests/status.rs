//! Reading and watching the client status file, against a fixture writer.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use semver::Version;
use serde_json::{Value, json};
use sixm_layers::outcome::{Launch, Outcome, outcome};
use sixm_layers::status::{LoaderState, Phase, ServerState, Status, read, watch};
use uuid::Uuid;

/// The example of observability.md §4.
const DOCUMENTED: &str = include_str!("fixtures/status.json");

/// A status file in a folder that is removed at the end of the test.
struct TempStatus(PathBuf);

impl TempStatus {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("sixm-status-{}", Uuid::new_v4()));
        fs::create_dir(&dir).expect("folder");
        Self(dir.join("sixm-client.json"))
    }

    /// Replaces the file as the client does: a temporary file, then a rename.
    fn write(&self, changes: &[(&str, Value)]) {
        let mut json: Value = serde_json::from_str(DOCUMENTED).expect("fixture");
        for (key, value) in changes {
            json[key] = value.clone();
        }
        let temporary = self.0.with_extension("json.tmp");
        fs::write(&temporary, json.to_string()).expect("write");
        fs::rename(&temporary, &self.0).expect("rename");
    }
}

impl Drop for TempStatus {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().expect("folder")).ok();
    }
}

#[test]
fn the_documented_file_reads_back() {
    let file = TempStatus::new();
    assert!(read(&file.0).expect("no client yet").is_none());
    file.write(&[]);
    let status = read(&file.0).expect("valid").expect("present");
    assert_eq!((status.schema, status.pid), (1, 15_152));
    assert_eq!(status.phase, Phase::InGame);
    assert_eq!(status.loader_state, LoaderState::Initialised);
    assert!(
        status
            .dll_path
            .to_string_lossy()
            .ends_with("sixm-client.dll")
    );
    let build = status.game_build.expect("game build");
    assert_eq!(build.pe_timestamp, 1_794_606_036);
    // A client that does not know the launch fields yet.
    assert_eq!(status.launch_nonce, None);
    assert_eq!(status.server_state, ServerState::None);

    let error = json!({ "code": "ticket_expired", "message": "The ticket expired." });
    file.write(&[
        ("server_state", json!("refused")),
        ("server_address", json!("play.example.net:30120")),
        ("last_error", error),
    ]);
    let status = read(&file.0).expect("valid").expect("present");
    assert_eq!(status.server_state, ServerState::Refused);
    let error = status.last_error.expect("the reason");
    assert_eq!(
        (error.code.as_str(), error.resource),
        ("ticket_expired", None)
    );
}

#[test]
fn a_file_of_another_schema_is_refused() {
    let file = TempStatus::new();
    // Another version may have changed any other field.
    file.write(&[("schema", json!(2)), ("phase", json!(7))]);
    let error = read(&file.0).expect_err("schema 2").to_string();
    assert_eq!(error, "the status file has schema 2, this version reads 1");
    fs::write(&file.0, "{").expect("write");
    let error = read(&file.0).expect_err("damaged").to_string();
    assert!(error.starts_with("invalid status file"), "{error}");
}

#[test]
fn watch_emits_each_phase_transition_once() {
    const LIMIT: Duration = Duration::from_secs(5);
    /// Longer than two polls.
    const QUIET: Duration = Duration::from_millis(600);
    let file = TempStatus::new();
    let (sender, seen) = mpsc::channel();
    let watched: &Path = &file.0;
    let handle = watch(watched, move |status| {
        sender.send((status.phase, status.loader_state)).ok();
    })
    .expect("watch");

    let steps = [
        ("loading", "initialising"),
        ("image_found", "initialising"),
        ("game_api_ready", "initialised"),
        ("in_game", "initialised"),
        ("shutting_down", "initialised"),
    ];
    let mut phases = Vec::new();
    for (index, (phase, loader)) in steps.into_iter().enumerate() {
        let step = [("phase", json!(phase)), ("loader_state", json!(loader))];
        file.write(&step);
        phases.push(seen.recv_timeout(LIMIT).expect(phase).0);
        if index == 1 {
            // The same state written again, and a damaged file, are not transitions.
            let again = [
                step[0].clone(),
                step[1].clone(),
                ("written_unix_ms", json!(1)),
            ];
            file.write(&again);
            assert!(seen.recv_timeout(QUIET).is_err());
            fs::write(&file.0, "{").expect("write");
            assert!(seen.recv_timeout(QUIET).is_err());
        }
    }
    assert_eq!(
        phases,
        [
            Phase::Loading,
            Phase::ImageFound,
            Phase::GameApiReady,
            Phase::InGame,
            Phase::ShuttingDown
        ]
    );
    drop(handle);
    file.write(&[("phase", json!("loading"))]);
    assert!(seen.recv_timeout(QUIET).is_err(), "stopped");
}

const NONCE: Uuid = Uuid::from_u128(7);
/// The path and the process of the documented file.
const INSTALLED: &str = r"C:\Users\u\AppData\Local\larp\mods\sixm-client.dll";
const PID: u32 = 15_152;

/// What a running start comes to when the client reports the documented file with these `changes`.
fn outcome_of(changes: &[(&str, Value)]) -> Outcome {
    let file = TempStatus::new();
    file.write(changes);
    let status = read(&file.0).expect("valid");
    judge(true, status.as_ref())
}

fn judge(is_running: bool, status: Option<&Status>) -> Outcome {
    let launch = Launch {
        dll_path: Path::new(INSTALLED),
        dll_version: &Version::new(0, 1, 0),
        pid: PID,
        nonce: NONCE,
        is_running,
    };
    outcome(&launch, status)
}

#[test]
fn matching_path_and_version_proceeds() {
    assert_eq!(outcome_of(&[]), Outcome::Runs);
    // The loader may give the path other letters, and Windows a prefix.
    let path = format!(r"\\?\{}", INSTALLED.to_uppercase());
    assert_eq!(outcome_of(&[("dll_path", json!(path))]), Outcome::Runs);
    let loading = [
        ("phase", json!("loading")),
        ("loader_state", json!("initialising")),
    ];
    assert_eq!(outcome_of(&loading), Outcome::Runs);
    let newer = outcome_of(&[("dll_version", json!("0.2.0"))]);
    let running = "0.2.0".to_owned();
    assert_eq!(newer, Outcome::OtherVersion { running });
    assert!(!newer.is_failure());
}

#[test]
fn dll_path_in_another_mods_folder_is_a_shadowing_copy() {
    let path = r"C:\larp\mods\sixm-client.dll";
    // An old copy that does not know the build: that it is the wrong one says more.
    let shadowed = outcome_of(&[
        ("dll_path", json!(path)),
        ("loader_state", json!("unsupported_build")),
    ]);
    assert!(shadowed.is_failure());
    let expected = Outcome::Shadowed {
        loaded: path.into(),
        installed: INSTALLED.into(),
    };
    assert_eq!(shadowed, expected);
}

#[test]
fn missing_file_or_unknown_pid_means_loading_failed() {
    assert_eq!(judge(true, None), Outcome::Waiting);
    assert_eq!(judge(false, None), Outcome::DidNotLoad);
    let file = TempStatus::new();
    file.write(&[("pid", json!(1))]);
    let status = read(&file.0).expect("valid");
    assert_eq!(judge(false, status.as_ref()), Outcome::DidNotLoad);
    // Another process of the same start, which has the nonce of its launch file.
    file.write(&[("pid", json!(1)), ("launch_nonce", json!(NONCE))]);
    let status = read(&file.0).expect("valid");
    assert_eq!(judge(true, status.as_ref()), Outcome::Runs);
}

#[test]
fn unsupported_build_shows_identity_and_no_retry() {
    let outcome = outcome_of(&[("loader_state", json!("unsupported_build"))]);
    assert!(outcome.is_failure());
    let Outcome::UnsupportedBuild { build: Some(build) } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(build.pe_timestamp, 1_794_606_036);
    let missing = outcome_of(&[("loader_state", json!("image_not_found"))]);
    assert_eq!(missing, Outcome::ImageNotFound);
}

#[test]
fn inert_second_instance_points_at_the_shadow_scan() {
    let inert = outcome_of(&[
        ("loader_state", json!("inert_second_instance")),
        ("dll_path", json!(r"C:\larp\mods\sixm-client (1).dll")),
    ]);
    assert_eq!(inert, Outcome::SecondInstance);
    assert!(inert.is_failure());
}

#[test]
fn refused_carries_the_server_reason() {
    let message = "the server speaks protocol 2, the client 1";
    let refused = outcome_of(&[
        ("server_state", json!("refused")),
        (
            "last_error",
            json!({ "code": "protocol", "message": message }),
        ),
    ]);
    let Outcome::Refused {
        reason: Some(reason),
    } = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(
        (reason.code.as_str(), reason.message.as_str()),
        ("protocol", message)
    );
}

#[test]
fn a_new_server_is_a_question_and_a_lost_one_is_the_end() {
    let key = "ab".repeat(32);
    let error = json!({ "code": "new-server", "message": "new", "fingerprint": key });
    let new = outcome_of(&[("server_state", json!("refused")), ("last_error", error)]);
    assert!(!new.is_failure());
    assert_eq!(new, Outcome::NewServer { fingerprint: key });

    let error = json!({ "code": "ticket_expired", "message": "too old" });
    let expired = outcome_of(&[("server_state", json!("refused")), ("last_error", error)]);
    assert!(!expired.is_failure());
    assert_eq!(expired, Outcome::TicketExpired);

    let error = json!({ "code": "connection-lost", "message": "timed out" });
    let lost = [("server_state", json!("none")), ("last_error", error)];
    assert!(matches!(
        outcome_of(&lost),
        Outcome::Refused { reason: Some(_) }
    ));
}

#[test]
fn poll_is_quarter_second_and_writes_once() {
    let file = TempStatus::new();
    let (seen, reports) = mpsc::channel();
    let _watch = watch(&file.0, move |status| {
        let _ = seen.send(status.written_unix_ms);
    })
    .expect("a thread");
    let started = Instant::now();
    for number in 0..100 {
        let address = json!(format!("server-{number}"));
        file.write(&[
            ("server_address", address),
            ("written_unix_ms", json!(number)),
        ]);
    }
    let mut count = 0;
    loop {
        count += 1;
        let written = reports.recv_timeout(Duration::from_secs(10));
        if written.expect("the last one is seen") == 99 {
            break;
        }
    }
    // One look right away, and one per quarter of a second.
    let looks = started.elapsed().as_millis() / 250 + 1;
    assert!(count <= looks, "{count} reports in {looks} looks");
    // The same again, but for the date, is not reported.
    let same = [("server_address", json!("server-99"))];
    file.write(&same);
    let more = reports.recv_timeout(Duration::from_millis(600));
    assert!(more.is_err(), "{more:?}");
}
