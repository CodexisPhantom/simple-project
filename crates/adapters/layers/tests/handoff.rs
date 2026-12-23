//! The launch file between the launcher and the client.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use sixm_layers::handoff::{PENDING_FILE, USED_FILE, consume, write_pending};
use sixm_layers::{Channel, ConnectOrigin, ConnectTarget, Error, LaunchRequest, Status, Ticket};
use uuid::Uuid;

/// A folder that is removed at the end of the test.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let name = format!("sixm-handoff-{}", Uuid::new_v4());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// 2026-02-14T09:07:02Z.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_771_060_022)
}

fn request() -> LaunchRequest {
    LaunchRequest::new(
        "play.example.net:30120".parse().expect("address"),
        ConnectOrigin::Uri,
        Channel::Stable,
        Version::new(0, 1, 0),
        now(),
    )
}

#[test]
fn write_then_consume_roundtrip_renames_to_used() {
    let dir = TempDir::new();
    let request = request();
    let path = write_pending(&request, &dir.0).expect("write");
    assert_eq!(path, dir.0.join(PENDING_FILE));
    let written = fs::read(&path).expect("the file");

    assert_eq!(consume(&dir.0, now()).expect("consume"), Some(request));
    assert_eq!(fs::read(dir.0.join(USED_FILE)).expect("kept"), written);
    let left: Vec<_> = fs::read_dir(&dir.0).expect("folder").collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn already_consumed_file_is_not_accepted_twice() {
    let dir = TempDir::new();
    assert_eq!(consume(&dir.0, now()).expect("no folder yet"), None);
    write_pending(&request(), &dir.0).expect("write");
    assert!(consume(&dir.0, now()).expect("consume").is_some());
    assert_eq!(consume(&dir.0, now()).expect("consumed"), None);

    // The next launch replaces what the last one left.
    let next = request();
    write_pending(&next, &dir.0).expect("write");
    assert_eq!(consume(&dir.0, now()).expect("consume"), Some(next));
}

#[test]
fn stale_file_outside_the_window_is_ignored() {
    let dir = TempDir::new();
    let request = request();
    write_pending(&request, &dir.0).expect("write");
    let at = |seconds| now() + Duration::from_secs(seconds);
    let error = consume(&dir.0, at(121)).expect_err("too old");
    assert!(matches!(error, Error::StaleLaunch { .. }), "{error}");
    let error = consume(&dir.0, now() - Duration::from_secs(121)).expect_err("in the future");
    assert!(matches!(error, Error::StaleLaunch { .. }), "{error}");
    assert!(dir.0.join(PENDING_FILE).exists(), "left for a report");
    assert_eq!(
        consume(&dir.0, at(120)).expect("just in time"),
        Some(request)
    );
}

#[test]
fn a_file_that_makes_no_sense_is_refused_and_left() {
    let dir = TempDir::new();
    let path = write_pending(&request(), &dir.0).expect("write");
    let good = fs::read_to_string(&path).expect("the file");
    let refusal = |text: &str| {
        fs::write(&path, text).expect("write");
        let error = consume(&dir.0, now()).expect_err(text);
        assert!(path.exists());
        error.to_string()
    };
    let other = refusal(&good.replace("\"schema\": 1", "\"schema\": 2"));
    assert_eq!(other, "pending.json has schema 2, this version reads 1");
    let address = refusal(&good.replace("play.example.net", "play example"));
    assert!(address.starts_with("invalid server address"), "{address}");
    for damaged in ["", "{}", &good[..good.len() / 2], &"x".repeat(100_000)] {
        assert!(refusal(damaged).starts_with("invalid launch file"));
    }
    // A newer launcher may say more.
    fs::write(&path, good.replacen('{', "{ \"ticket\": null,", 1)).expect("write");
    assert!(consume(&dir.0, now()).expect("consume").is_some());
}

#[cfg(unix)]
#[test]
fn the_launch_file_belongs_to_the_user_alone() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    fs::create_dir(&dir.0).expect("a folder with the usual permissions");
    let path = write_pending(&request(), &dir.0).expect("write");
    let mode = |path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&dir.0), 0o700);
    assert_eq!(mode(&path), 0o600);
}

#[test]
fn nonce_mismatch_between_launch_and_status_is_reported() {
    let request = request();
    let status = |nonce: Option<Uuid>| -> Status {
        let mut json: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/status.json")).expect("fixture");
        json["launch_nonce"] = serde_json::to_value(nonce).expect("nonce");
        serde_json::from_value(json).expect("status")
    };
    assert!(
        status(Some(request.nonce))
            .check_launch(request.nonce)
            .is_ok()
    );

    let other = Uuid::new_v4();
    for (found, text) in [(Some(other), other.to_string()), (None, "none".to_owned())] {
        let error = status(found)
            .check_launch(request.nonce)
            .expect_err("not ours");
        assert_eq!(
            error.to_string(),
            format!("the client answers launch {text}, not {}", request.nonce)
        );
    }
}

#[test]
fn a_ticket_gets_to_the_client_and_into_no_log() {
    let dir = TempDir::new();
    let mut request = request();
    request.ticket = Some(Ticket(std::array::from_fn(|at| at as u8)));
    let path = write_pending(&request, &dir.0).expect("write");
    let text = fs::read_to_string(path).expect("the file");
    let document: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let ticket = document["ticket"].as_str().expect("a text").to_owned();
    assert_eq!(ticket.len(), 218, "163 bytes in base64url");
    let shown = format!("{request} {request:?}");
    assert!(
        !shown.contains(&ticket) && !shown.contains("1, 2, 3"),
        "{shown}"
    );
    assert_eq!(consume(&dir.0, now()).expect("consume"), Some(request));

    for bad in ["", "!", &ticket[1..], &format!("{ticket}AAAA")] {
        let text = text.replace(&ticket, bad);
        fs::write(dir.0.join(PENDING_FILE), text).expect("write");
        let error = consume(&dir.0, now()).expect_err(bad);
        assert!(matches!(error, Error::LaunchFile(_)), "{error}");
        assert!(!error.to_string().contains(&ticket[1..]), "{error}");
    }
}

/// A row of the list and a link lead to the same place in the same way.
#[test]
fn a_row_and_a_link_write_the_same_file() {
    let row: ConnectTarget = "play.example.net:30120".parse().expect("address");
    let link = ConnectTarget::from_link("sixm://play.example.net:30120").expect("a link");
    let written = [
        (row, ConnectOrigin::Browser, Some(Ticket([7; 163]))),
        (link, ConnectOrigin::Uri, None),
    ]
    .map(|(target, origin, ticket)| {
        let dir = TempDir::new();
        let mut request = LaunchRequest::new(
            target,
            origin,
            Channel::Stable,
            Version::new(0, 1, 0),
            now(),
        );
        (request.nonce, request.ticket) = (Uuid::nil(), ticket);
        let path = write_pending(&request, &dir.0).expect("write");
        let text = fs::read(path).expect("the file");
        let mut document: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
        let keys = document.as_object_mut().expect("an object");
        assert_eq!(keys.remove("ticket").is_some(), request.ticket.is_some());
        // Where the address came from is the one other thing that differs, and is meant to.
        let origin = keys.remove("origin").expect("an origin");
        (document, origin)
    });
    let [(row, from_row), (link, from_link)] = written;
    assert_eq!(row, link);
    assert_ne!(from_row, from_link);
}
