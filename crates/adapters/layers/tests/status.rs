//! Reading and watching the client status file, against a fixture writer.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use sixm_layers::status::{LoaderState, Phase, ServerState, read, watch};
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
