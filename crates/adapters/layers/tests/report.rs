//! What goes into a diagnostics report, what is left out, and that it says so.
#![cfg(feature = "install")]

mod common;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::Folder;
use sixm_layers::report::{CAPS, Caps, Report, ReportRequest, collect};

/// 2026-01-02, half past three in the morning.
const NOW: Duration = Duration::from_secs(1_767_324_600);
const TODAY: &str = "data/logs/client/client-7.2026-01-02.log";
const YESTERDAY: &str = "data/logs/server/server-6.2026-01-01.log";

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + NOW
}

/// A folder of SixM, with everything the user can give away.
struct Setup {
    folder: Folder,
    request: ReportRequest,
}

impl Setup {
    fn new() -> Self {
        let folder = Folder::new();
        let request = ReportRequest {
            data_dir: folder.0.join("data"),
            launcher_dir: folder.0.join("data"),
            launch: Some(folder.0.join("data/launch/pending.used.json")),
            layer_logs: vec![folder.0.join("layer/play.log")],
            machine: "layer: larp 1.3.0".to_owned(),
            include_dumps: true,
            include_recording: true,
        };
        Self { folder, request }
    }

    /// Writes a file that was changed this many seconds before now.
    fn file(&self, name: &str, bytes: &[u8], age: u64) {
        let path = self.folder.file(name, bytes);
        let file = File::options().write(true).open(path).expect("open");
        let changed = now() - Duration::from_secs(age);
        file.set_modified(changed).expect("changed");
    }

    fn report(&self, caps: Caps) -> Report {
        collect(&self.request, now(), caps)
    }

    /// Writes the report and reads all files in it.
    fn written(&self, caps: Caps) -> BTreeMap<String, String> {
        let folder = self.folder.0.join("exports");
        let path = self.report(caps).write(&[folder]).expect("written");
        read(&path)
    }
}

fn read(path: &Path) -> BTreeMap<String, String> {
    let file = File::open(path).expect("the report");
    let mut zip = zip::ZipArchive::new(file).expect("a zip");
    let files = (0..zip.len()).map(|index| {
        let mut file = zip.by_index(index).expect("a file");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("read");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (file.name().expect("a name").into_owned(), text)
    });
    files.collect()
}

fn names(report: &Report) -> Vec<&str> {
    report.entries().iter().map(|it| it.name.as_str()).collect()
}

#[test]
fn missing_sources_are_listed_in_manifest_txt() {
    let it = Setup::new();
    it.file(TODAY, b"started\n", 0);
    it.file("data/logs/client/client-1.2025-12-31.log", b"old\n", 0);
    let files = it.written(CAPS);
    let expected = [
        "logs/client/client-7.2026-01-02.log",
        "machine.txt",
        "manifest.txt",
    ];
    assert_eq!(files.keys().collect::<Vec<_>>(), expected);
    let manifest = &files["manifest.txt"];
    for what in [
        "crash records",
        "minidumps",
        "exit test",
        "recordings",
        "client status",
        "settings",
        "launch file",
        "log of the layer",
    ] {
        assert!(
            manifest.contains(&format!("missing: {what}\n")),
            "{manifest}"
        );
    }
    assert!(manifest.contains("client-7.2026-01-02.log: 8 bytes, 0 redacted\n"));
}

#[test]
fn everything_there_is_goes_in() {
    let it = Setup::new();
    it.file(TODAY, b"", 0);
    it.file(YESTERDAY, b"", 0);
    for number in 0..7 {
        it.file(&format!("data/dumps/client-{number}.txt"), b"", number);
        it.file(&format!("data/dumps/client-{number}.dmp"), b"", number);
    }
    it.file("data/sessions/3/old.sixmrec", b"", 9);
    it.file("data/sessions/4/new.sixmrec", b"", 1);
    it.file("data/sessions/4/exit-test.json", b"{}", 1);
    it.file("data/status/sixm-client.json", b"{}", 0);
    it.file("data/config.toml", b"", 0);
    it.file("data/launch/pending.used.json", b"{}", 0);
    it.file("layer/play.log", b"", 0);
    let expected = [
        "logs/client/client-7.2026-01-02.log",
        "logs/server/server-6.2026-01-01.log",
        "dumps/client-0.txt",
        "dumps/client-1.txt",
        "dumps/client-2.txt",
        "dumps/client-3.txt",
        "dumps/client-4.txt",
        "dumps/client-0.dmp",
        "dumps/client-1.dmp",
        "exit-test.json",
        "recording/new.sixmrec",
        "status.json",
        "config.json",
        "launch.json",
        "layer/play.log",
    ];
    assert_eq!(names(&it.report(CAPS)), expected);
    assert_eq!(it.written(CAPS).len(), expected.len() + 2);
}

#[test]
fn drop_order_is_recordings_then_dump_then_yesterday() {
    let it = Setup::new();
    let kilobyte = [b'\n'; 1000];
    it.file(TODAY, &kilobyte, 0);
    it.file(YESTERDAY, &kilobyte, 0);
    it.file("data/dumps/client-1.dmp", &kilobyte, 5);
    it.file("data/dumps/client-2.dmp", &kilobyte, 1);
    it.file("data/sessions/4/a.sixmrec", &kilobyte, 0);
    let today = "logs/client/client-7.2026-01-02.log";
    let yesterday = "logs/server/server-6.2026-01-01.log";
    let (newer, older) = ("dumps/client-2.dmp", "dumps/client-1.dmp");
    let with = |total_bytes| {
        let report = it.report(Caps {
            total_bytes,
            ..CAPS
        });
        assert!(report.size() <= total_bytes);
        report
    };
    let recording = "recording/a.sixmrec";
    assert_eq!(
        names(&with(5000)),
        [today, yesterday, newer, older, recording]
    );
    assert_eq!(names(&with(4999)), [today, yesterday, newer, older]);
    assert_eq!(names(&with(3999)), [today, yesterday, newer]);
    assert_eq!(names(&with(2999)), [today, newer]);
    let files = it.written(Caps {
        total_bytes: 2999,
        ..CAPS
    });
    let manifest = &files["manifest.txt"];
    let dropped = [recording, older, yesterday];
    let dropped = dropped.map(|it| format!("dropped for its size: {it}, 1000 bytes\n"));
    assert!(manifest.contains(&dropped.concat()), "{manifest}");
}

#[test]
fn a_long_text_is_cut_at_its_start() {
    let it = Setup::new();
    it.file(TODAY, b"token=abc\nfirst\nlast\n", 0);
    let caps = Caps {
        per_text_bytes: 15,
        ..CAPS
    };
    let files = it.written(caps);
    // Not even half of the first line, which says what the rest of it is.
    assert_eq!(
        files["logs/client/client-7.2026-01-02.log"],
        "first\nlast\n"
    );
    let manifest = &files["manifest.txt"];
    let line = "cut short: logs/client/client-7.2026-01-02.log, the last 15 of 21 bytes";
    assert!(manifest.contains(line), "{manifest}");
}

#[test]
fn privacy_pass_replaces_values_and_counts_per_file() {
    let it = Setup::new();
    it.file(TODAY, b"token=abc\npassword=x y\nlicense_key=1\n", 0);
    it.file("layer/play.log", b"nothing\n", 0);
    let files = it.written(CAPS);
    let expected = "token=<redacted>\npassword=<redacted>\nlicense_key=<redacted>\n";
    assert_eq!(files["logs/client/client-7.2026-01-02.log"], expected);
    let manifest = &files["manifest.txt"];
    assert!(
        manifest.contains("client-7.2026-01-02.log: 60 bytes, 3 redacted\n"),
        "{manifest}"
    );
    assert!(
        manifest.contains("play.log: 8 bytes, 0 redacted\n"),
        "{manifest}"
    );
}

#[test]
fn no_dumps_excludes_dmp_and_says_so() {
    let mut it = Setup::new();
    it.file("data/dumps/client-1.dmp", b"memory", 0);
    it.file("data/dumps/client-1.txt", b"record", 0);
    it.file("data/sessions/4/a.sixmrec", b"others", 0);
    it.request.include_dumps = false;
    it.request.include_recording = false;
    let files = it.written(CAPS);
    assert!(
        files
            .keys()
            .all(|it| !it.ends_with(".dmp") && !it.ends_with(".sixmrec"))
    );
    assert!(files.contains_key("dumps/client-1.txt"));
    let manifest = &files["manifest.txt"];
    assert!(
        manifest.contains("left out by the user: 1 minidumps"),
        "{manifest}"
    );
    assert!(
        manifest.contains("left out by the user: a recording"),
        "{manifest}"
    );
}

#[test]
fn caps_are_taken_from_constants() {
    assert_eq!(CAPS.total_bytes, 100 * 1024 * 1024);
    // A log of a day has about 7 MB.
    assert_eq!(CAPS.per_text_bytes, 16 * 1024 * 1024);
}

#[test]
fn capped_settings_file_is_redacted_field_by_field() {
    let it = Setup::new();
    let settings = br#"
        # my password is hunter2
        channel = "beta"
        [services]
        refresh_token = """
        abc
        def"""
        api_key = ["one", "two"]
    "#;
    it.file("data/config.toml", settings, 0);
    let settings = &it.written(CAPS)["config.json"];
    let settings: serde_json::Value = serde_json::from_str(settings).expect("JSON");
    let services = serde_json::json!({ "refresh_token": "<redacted>", "api_key": "<redacted>" });
    let expected = serde_json::json!({ "channel": "beta", "services": services });
    assert_eq!(settings, expected);

    // One with a mistake is not shown, not even in the error.
    it.file("data/config.toml", b"token = abc", 0);
    let files = it.written(CAPS);
    assert!(!files.contains_key("config.json"));
    let manifest = &files["manifest.txt"];
    assert!(
        manifest.contains("skipped: config.json, it is no TOML"),
        "{manifest}"
    );
}

/// The launcher logs none of these. This is for the day somebody makes a mistake.
#[test]
fn token_never_in_report() {
    let it = Setup::new();
    let secrets = ["access-Zm9vYmFy", "refresh-cXV4", "hunter2 and more"];
    let [access, refresh, password] = secrets;
    let log = format!(
        "authorization: Bearer {access}\n\
         answer {{\"access_token\":\"{access}\",\"refresh_token\":\"{refresh}\"}}\n\
         INFO refresh_token={refresh}\nWARN form email=ana@example.test password=\"{password}\"\n"
    );
    it.file(TODAY, log.as_bytes(), 0);
    it.file("layer/play.log", log.as_bytes(), 0);
    let files = it.written(CAPS);
    for (name, text) in &files {
        for secret in secrets.iter().chain(&["ana@example.test"]) {
            assert!(!text.contains(secret), "{name}: {text}");
        }
    }
}

#[test]
fn launch_file_ticket_is_redacted() {
    let it = Setup::new();
    let ticket = "c2VhbGVkIHRpY2tldA0123456789";
    let launch = serde_json::json!({
        "schema": 1,
        "target": { "host": "play.example.net", "port": 30120 },
        "ticket": ticket,
    });
    it.file(
        "data/launch/pending.used.json",
        launch.to_string().as_bytes(),
        0,
    );
    it.file(TODAY, format!("joined with {ticket}\n").as_bytes(), 0);
    it.file(
        "layer/play.log",
        format!("args: {ticket}{ticket}\n").as_bytes(),
        0,
    );
    let files = it.written(CAPS);
    assert!(files.values().all(|it| !it.contains(ticket)), "{files:?}");
    let mut expected = launch;
    expected["ticket"] = "<redacted>".into();
    let found: serde_json::Value = serde_json::from_str(&files["launch.json"]).expect("JSON");
    assert_eq!(found, expected);
    let manifest = &files["manifest.txt"];
    assert!(
        manifest.contains(" bytes, 1 redacted\nlayer/play.log"),
        "{manifest}"
    );
}

/// The folder of the launcher may be one that only an administrator can write to.
#[test]
fn the_next_folder_is_taken_when_one_cannot_be_written() {
    let it = Setup::new();
    let blocked = it.folder.file("a-file", b"").join("exports");
    let folder = it.folder.0.join("exports");
    let report = it.report(CAPS);
    let path = report
        .write(&[blocked.clone(), folder.clone()])
        .expect("written");
    assert_eq!(path, folder.join("sixm-report-2026-01-02T033000Z.zip"));
    let left = std::fs::read_dir(folder).expect("the folder").count();
    assert_eq!(left, 1, "no part is left");
    assert!(report.write(&[blocked]).is_err());
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed() {
    let it = Setup::new();
    let secret = it.folder.file("id_ed25519", b"key");
    let logs = it.folder.0.join("data/logs/client");
    std::fs::create_dir_all(&logs).expect("a folder");
    let link = logs.join("client-1.2026-01-02.log");
    std::os::unix::fs::symlink(secret, link).expect("a link");
    assert_eq!(names(&it.report(CAPS)), [""; 0]);
}
