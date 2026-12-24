//! Fixture tests for `resource.toml`: minimal, full (`phone`) and ten invalid manifests.

use std::time::{Duration, Instant};

use sixm_common::SessionId;
use sixm_net::PlayerId;
use sixm_resources::{Manifest, UiDirection};
use sixm_security::{DeclaredEvents, RatePolicy, ResourceId, Scalar, Value};

const MINIMAL: &str = include_str!("fixtures/minimal.toml");
const FULL: &str = include_str!("fixtures/full.toml");
const UNKNOWN_KEYS: &str = include_str!("fixtures/unknown_keys.toml");

#[test]
fn parses_minimal_fixture() {
    let manifest = Manifest::parse(MINIMAL).expect("minimal fixture parses");
    assert_eq!(manifest.manifest_version, 1);
    assert_eq!(manifest.name.as_str(), "minimal");
    assert_eq!(manifest.version.to_string(), "0.1.0");
    assert!(manifest.shared_scripts.is_empty());
    assert!(manifest.client_scripts.is_empty());
    assert!(manifest.server_scripts.is_empty());
    assert!(manifest.files.is_empty());
    assert!(manifest.ui_page.is_none());
    assert!(manifest.events.is_empty());
    assert!(manifest.exports.is_empty());
    assert!(manifest.commands.is_empty());
}

#[test]
fn parses_full_phone_fixture_and_tracks_implied_capability() {
    let manifest = Manifest::parse(FULL).expect("full fixture parses");
    assert_eq!(manifest.name.as_str(), "phone");
    assert_eq!(manifest.version.to_string(), "1.2.0");
    assert_eq!(manifest.author, "Example");
    assert_eq!(manifest.description, "In-game phone with typed events");
    assert_eq!(manifest.license, "MIT");
    assert_eq!(manifest.shared_scripts.len(), 1);
    assert_eq!(manifest.client_scripts.len(), 2);
    assert_eq!(manifest.server_scripts.len(), 1);
    assert_eq!(manifest.files.len(), 4);
    assert_eq!(manifest.ui_page.as_ref().unwrap().as_str(), "ui/index.html");
    assert_eq!(manifest.ui_callbacks.len(), 2);
    assert_eq!(manifest.ui_callbacks[0].name, "close");
    assert_eq!(
        manifest.ui_callbacks[0].direction,
        UiDirection::PageToScript
    );
    assert_eq!(manifest.ui_callbacks[1].name, "contacts");
    assert_eq!(
        manifest.ui_callbacks[1].direction,
        UiDirection::ScriptToPage
    );
    assert_eq!(manifest.dependencies.len(), 2);
    assert!(
        manifest
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "ui.page"),
        "ui_page must imply ui.page"
    );
    assert_eq!(manifest.events.len(), 2);
    assert_eq!(manifest.events[0].name, "phone:send");
    assert_eq!(manifest.events[0].burst, 16);
    assert_eq!(manifest.events[0].max_payload, 512);
    assert_eq!(manifest.events[1].name, "phone:receive");
    assert_eq!(manifest.exports.len(), 1);
    assert_eq!(manifest.exports[0].name, "getContactCount");
    assert_eq!(manifest.commands.len(), 1);
    assert_eq!(manifest.commands[0].name, "phone");
    assert_eq!(manifest.limits.memory_mb, 4);
    assert_eq!(manifest.limits.cpu_ms_per_tick, 0.5);
    assert_eq!(manifest.limits.threads, Some(32));
}

#[test]
fn full_manifest_parses_within_one_millisecond() {
    // Warm up once so cold-start page faults and allocator setup on unoptimized CI do not count.
    let warm = Manifest::parse(FULL).expect("full fixture parses");
    assert_eq!(warm.name.as_str(), "phone");

    const RUNS: usize = 5;
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let start = Instant::now();
        let manifest = Manifest::parse(FULL).expect("full fixture parses");
        let elapsed = start.elapsed();
        assert_eq!(manifest.name.as_str(), "phone");
        best = best.min(elapsed);
    }
    assert!(
        best <= Duration::from_millis(1),
        "best of {RUNS} full manifest parses after warm-up took {best:?}, budget is <= 1 ms"
    );
}

#[test]
fn rejects_all_ten_invalid_manifests_with_key_and_reason() {
    let cases: [(&str, &str, &str); 10] = [
        ("unknown_key.toml", "ui_pages", "unknown key"),
        ("manifest_version.toml", "manifest_version", "unsupported"),
        ("name.toml", "name", "resource name"),
        ("version.toml", "version", "semver"),
        ("path_traversal.toml", "client_scripts", ".."),
        ("dependency.toml", "dependencies", "name@semver-req"),
        ("capability.toml", "capabilities", "unknown capability"),
        ("event_name.toml", "events", "resource name"),
        ("schema.toml", "events", "unknown schema type"),
        ("limits.toml", "limits", "memory_mb"),
    ];
    assert_eq!(cases.len(), 10);
    for (file, key, reason) in cases {
        let text = match file {
            "unknown_key.toml" => include_str!("fixtures/invalid/unknown_key.toml"),
            "manifest_version.toml" => include_str!("fixtures/invalid/manifest_version.toml"),
            "name.toml" => include_str!("fixtures/invalid/name.toml"),
            "version.toml" => include_str!("fixtures/invalid/version.toml"),
            "path_traversal.toml" => include_str!("fixtures/invalid/path_traversal.toml"),
            "dependency.toml" => include_str!("fixtures/invalid/dependency.toml"),
            "capability.toml" => include_str!("fixtures/invalid/capability.toml"),
            "event_name.toml" => include_str!("fixtures/invalid/event_name.toml"),
            "schema.toml" => include_str!("fixtures/invalid/schema.toml"),
            "limits.toml" => include_str!("fixtures/invalid/limits.toml"),
            other => panic!("unexpected fixture {other}"),
        };
        let err = Manifest::parse(text).expect_err(file);
        let message = err.to_string();
        assert!(
            message.contains(key),
            "{file}: expected key `{key}` in `{message}`"
        );
        assert!(
            message.contains(reason),
            "{file}: expected reason `{reason}` in `{message}`"
        );
    }
}

#[test]
fn unknown_keys_fixture_covers_every_table() {
    let keys = [
        "ui_pages",
        "extra_limit_key",
        "extra_callback_key",
        "extra_event_key",
        "extra_export_key",
        "extra_command_key",
    ];
    for key in keys {
        assert!(UNKNOWN_KEYS.contains(key), "fixture missing `{key}`");
    }
    let err = Manifest::parse(UNKNOWN_KEYS).expect_err("unknown keys must be rejected");
    assert!(err.to_string().contains("unknown key ui_pages"), "{err}");

    for target in keys {
        let filtered = UNKNOWN_KEYS
            .lines()
            .filter(|line| {
                let line = line.trim_start();
                keys.iter()
                    .filter(|key| **key != target)
                    .all(|key| !line.starts_with(key))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let err = Manifest::parse(&filtered).expect_err("unknown key must be rejected");
        let message = err.to_string();
        assert!(
            message.contains(&format!("unknown key {target}")),
            "{target}: {message}"
        );
    }
}

/// The declarations of a manifest are what the sender encodes and the receiver checks.
#[test]
fn declared_events_are_enforced_and_an_undeclared_one_is_refused_at_start() {
    let declare = |text: &str| {
        let manifest = Manifest::parse(text).expect("fixture parses");
        let events: Result<Vec<_>, _> = manifest.events.iter().map(|e| e.declaration()).collect();
        events
    };
    let limits = sixm_security::Limits::default();
    let events = declare(FULL).expect("every type can be sent");
    let events = DeclaredEvents::declare(ResourceId(1), events, &limits).expect("valid");

    let id = events.id("phone:send").expect("declared");
    let found = events
        .lookup(id, sixm_security::Direction::ClientToServer, SessionId(1))
        .expect("a client may send it");
    assert_eq!(*found.schema.rate(), RatePolicy::new(8, 16));
    assert_eq!(found.schema.max_payload(), 512);
    let to = ("to", Value::Player(PlayerId(2)));
    let sent = found.schema.encode(&[to, ("text", Value::Text("hi"))]);
    let sent = sent.expect("within the bounds");
    let received = found
        .schema
        .validate(sent.as_bytes())
        .expect("the same schema");
    assert_eq!(received.get("text"), Some(Scalar::Text("hi")));
    let error = found.schema.encode(&[to, ("text", Value::Text(""))]);
    assert_eq!(
        error.expect_err("too short").to_string(),
        "field `text`: 0 bytes, outside 1..280"
    );

    let error = events.id("phone:hangup").expect_err("not in the manifest");
    assert!(error.to_string().contains("phone:hangup"), "{error}");

    let optional = FULL.replace("string:1..280", "optional<list<u8:1..9>>");
    let fields = &declare(&optional).expect("an optional list")[0].fields;
    assert!(fields[0].name == "text" && fields[0].optional, "{fields:?}");
    let unsendable = FULL.replace("string:1..280", "list<bool>");
    let error = declare(&unsendable).expect_err("a list of booleans");
    assert!(error.to_string().contains("field `text`"), "{error}");
}
