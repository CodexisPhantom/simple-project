use std::collections::BTreeSet;

use super::{
    CAPABILITY_NAMES, MAX_CAPABILITIES, MAX_COMMANDS, MAX_EVENTS, MAX_EXPORTS, MAX_MANIFEST_BYTES,
    MAX_SCRIPT_ENTRIES, Manifest,
};

fn base(extra: &str) -> String {
    format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
}

fn assert_err_key(manifest: &str, key: &str) -> String {
    let err = Manifest::parse(manifest).expect_err(manifest);
    let message = err.to_string();
    assert!(
        message.contains(key),
        "expected error naming `{key}`, got: {message}"
    );
    message
}

#[test]
fn minimal_manifest_gets_documented_defaults() {
    let manifest =
        Manifest::parse("manifest_version = 1\nname = \"minimal\"\nversion = \"0.1.0\"\n").unwrap();
    assert_eq!(manifest.manifest_version, 1);
    assert_eq!(manifest.name.as_str(), "minimal");
    assert_eq!(manifest.version.to_string(), "0.1.0");
    assert_eq!(manifest.author, "");
    assert_eq!(manifest.description, "");
    assert_eq!(manifest.license, "");
    assert!(manifest.shared_scripts.is_empty());
    assert!(manifest.client_scripts.is_empty());
    assert!(manifest.server_scripts.is_empty());
    assert!(manifest.files.is_empty());
    assert!(manifest.ui_page.is_none());
    assert!(manifest.ui_callbacks.is_empty());
    assert!(manifest.dependencies.is_empty());
    assert!(manifest.capabilities.is_empty());
    assert!(manifest.events.is_empty());
    assert!(manifest.exports.is_empty());
    assert!(manifest.commands.is_empty());
    assert_eq!(manifest.limits, super::Limits::default());
}

#[test]
fn rejects_missing_and_wrong_manifest_version() {
    let err = Manifest::parse("name = \"phone\"\nversion = \"1.0.0\"\n").unwrap_err();
    assert!(err.to_string().contains("manifest_version"), "{err}");
    let err = Manifest::parse("manifest_version = 2\nname = \"phone\"\nversion = \"1.0.0\"\n")
        .unwrap_err();
    assert!(err.to_string().contains("manifest_version"), "{err}");
    assert!(err.to_string().contains("unsupported"), "{err}");
}

#[test]
fn rejects_bad_resource_name_and_missing_name() {
    let err = Manifest::parse("manifest_version = 1\nversion = \"1.0.0\"\n").unwrap_err();
    assert!(err.to_string().contains("name"), "{err}");

    for bad in ["Phone", "_phone", "phone!", "", &"a".repeat(65)] {
        let manifest = format!("manifest_version = 1\nname = \"{bad}\"\nversion = \"1.0.0\"\n");
        let message = assert_err_key(&manifest, "name");
        assert!(message.contains("resource name"), "{message}");
    }
}

#[test]
fn rejects_bad_semver_and_wrong_type_with_key() {
    let err =
        Manifest::parse("manifest_version = 1\nname = \"phone\"\nversion = \"1.x\"\n").unwrap_err();
    assert!(err.to_string().contains("version"), "{err}");
    assert!(err.to_string().contains("semver"), "{err}");

    let err = Manifest::parse(&base("author = 7\n")).unwrap_err();
    assert!(err.to_string().contains("author"), "{err}");
}

#[test]
fn script_sections_are_capped_at_512() {
    let entries = (0..=MAX_SCRIPT_ENTRIES)
        .map(|index| format!("\"file{index}.lua\""))
        .collect::<Vec<_>>()
        .join(", ");
    let err = Manifest::parse(&base(&format!("client_scripts = [{entries}]\n"))).unwrap_err();
    assert!(err.to_string().contains("client_scripts"), "{err}");
    assert!(err.to_string().contains("cap"), "{err}");
}

#[test]
fn rejects_manifest_over_64_kib() {
    let mut text = base("");
    text.push('#');
    while text.len() <= MAX_MANIFEST_BYTES {
        text.push('x');
    }
    let err = Manifest::parse(&text).unwrap_err();
    assert!(err.to_string().contains("manifest"), "{err}");
    assert!(err.to_string().contains("65536"), "{err}");
}

#[test]
fn rejects_parent_absolute_and_windows_paths() {
    for (section, path) in [
        ("client_scripts", "../client.lua"),
        ("client_scripts", "/client.lua"),
        ("client_scripts", "C:/client.lua"),
        ("files", "data\\\\contacts.json"),
        ("files", "./data/contacts.json"),
        ("files", "data//contacts.json"),
    ] {
        let err = Manifest::parse(&base(&format!("{section} = [\"{path}\"]\n"))).unwrap_err();
        assert!(err.to_string().contains(section), "{err}");
        assert!(err.to_string().contains("path"), "{err}");
    }
}

#[test]
fn rejects_manifest_entry_path_in_declared_sections() {
    for section in [
        "shared_scripts",
        "client_scripts",
        "server_scripts",
        "files",
    ] {
        for value in ["resource.toml", "Resource.toml"] {
            let err = Manifest::parse(&base(&format!("{section} = [\"{value}\"]\n"))).unwrap_err();
            let message = err.to_string();
            assert!(message.contains(section), "{message}");
            assert!(message.contains("manifest entry"), "{message}");
        }
    }
    let err = Manifest::parse(&base("ui_page = \"resource.toml\"\n")).unwrap_err();
    assert!(err.to_string().contains("ui_page"), "{err}");
    assert!(err.to_string().contains("manifest entry"), "{err}");
}

#[test]
fn rejects_case_variant_duplicate_paths() {
    let err = Manifest::parse(&base(
        "client_scripts = [\"client/main.lua\"]\nfiles = [\"Client/Main.lua\"]\n",
    ))
    .unwrap_err();
    let message = err.to_string();
    assert!(message.contains("client/main.lua"), "{message}");
    assert!(message.contains("Client/Main.lua"), "{message}");
    assert!(message.contains("client_scripts"), "{message}");
    assert!(message.contains("case-insensitive"), "{message}");

    let err =
        Manifest::parse(&base("files = [\"ui/index.html\", \"UI/Index.html\"]\n")).unwrap_err();
    assert!(err.to_string().contains("case-insensitive"), "{err}");

    let err = Manifest::parse(&base(
        "files = [\"ui/index.html\"]\nui_page = \"UI/index.html\"\n",
    ))
    .unwrap_err();
    assert!(err.to_string().contains("ui_page"), "{err}");
    assert!(err.to_string().contains("case-insensitive"), "{err}");

    let manifest = Manifest::parse(&base(
        "files = [\"ui/index.html\"]\nui_page = \"ui/index.html\"\n",
    ))
    .unwrap();
    assert_eq!(manifest.declared_paths().len(), 1);
}

#[test]
fn rejects_bad_dependencies_and_unknown_capability() {
    let err = Manifest::parse(&base("dependencies = [\"core\"]\n")).unwrap_err();
    assert!(err.to_string().contains("dependencies"), "{err}");
    assert!(err.to_string().contains("name@semver-req"), "{err}");

    let err = Manifest::parse(&base("capabilities = [\"game.teleport\"]\n")).unwrap_err();
    assert!(err.to_string().contains("capabilities"), "{err}");
    assert!(err.to_string().contains("unknown capability"), "{err}");
}

#[test]
fn capabilities_are_capped_at_32() {
    let entries = (0..=MAX_CAPABILITIES)
        .map(|_| "\"game.read\"".to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let err = Manifest::parse(&base(&format!("capabilities = [{entries}]\n"))).unwrap_err();
    assert!(err.to_string().contains("capabilities"), "{err}");
    assert!(err.to_string().contains("cap"), "{err}");
}

#[test]
fn ui_page_implies_ui_page_capability_and_needs_dns_label() {
    let manifest = Manifest::parse(&base("ui_page = \"ui/index.html\"\n")).unwrap();
    assert_eq!(
        manifest.capabilities,
        BTreeSet::from([super::Capability::ui_page()])
    );
    assert!(
        manifest
            .capabilities
            .iter()
            .any(|cap| cap.as_str() == "ui.page")
    );

    let err = Manifest::parse(
        "manifest_version = 1\nname = \"my_resource\"\nversion = \"1.0.0\"\nui_page = \"ui/index.html\"\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("ui_page"), "{err}");

    let err = Manifest::parse(
        "manifest_version = 1\nname = \"app\"\nversion = \"1.0.0\"\nui_page = \"ui/index.html\"\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("ui_page"), "{err}");
}

#[test]
fn parses_ui_callbacks_and_rejects_bad_shape() {
    let manifest = Manifest::parse(&base(
        "ui_page = \"ui/index.html\"\n\
         [[ui_callbacks]]\nname = \"close\"\ndirection = \"page_to_script\"\nreturns = \"bool\"\n\
         [[ui_callbacks]]\nname = \"contacts\"\ndirection = \"script_to_page\"\n\
         fields = { contacts = \"list<string:1..64>\" }\n",
    ))
    .unwrap();
    assert_eq!(manifest.ui_callbacks.len(), 2);
    assert_eq!(manifest.ui_callbacks[0].name, "close");
    assert!(manifest.ui_callbacks[0].returns.is_some());
    assert_eq!(manifest.ui_callbacks[1].fields.len(), 1);

    let err = Manifest::parse(&base(
        "[[ui_callbacks]]\nname = \"bad name\"\ndirection = \"page_to_script\"\n",
    ))
    .unwrap_err();
    assert!(err.to_string().contains("ui_callbacks"), "{err}");

    let err = Manifest::parse(&base(
        "[[ui_callbacks]]\nname = \"close\"\ndirection = \"sideways\"\n",
    ))
    .unwrap_err();
    assert!(err.to_string().contains("ui_callbacks"), "{err}");
    assert!(err.to_string().contains("direction"), "{err}");
}

#[test]
fn manifest_list_caps_are_enforced() {
    let events = "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\n"
        .repeat(MAX_EVENTS + 1);
    let err = Manifest::parse(&base(&events)).unwrap_err();
    assert!(err.to_string().contains("events"), "{err}");
    assert!(err.to_string().contains("cap"), "{err}");

    let exports = "[[exports]]\nname = \"x\"\nside = \"server\"\n".repeat(MAX_EXPORTS + 1);
    let err = Manifest::parse(&base(&exports)).unwrap_err();
    assert!(err.to_string().contains("exports"), "{err}");
    assert!(err.to_string().contains("cap"), "{err}");

    let commands = "[[commands]]\nname = \"x\"\n".repeat(MAX_COMMANDS + 1);
    let err = Manifest::parse(&base(&commands)).unwrap_err();
    assert!(err.to_string().contains("commands"), "{err}");
    assert!(err.to_string().contains("cap"), "{err}");
}

#[test]
fn unknown_keys_fail_in_every_table() {
    let root_err = Manifest::parse(&base("ui_pages = []\n")).unwrap_err();
    assert!(
        root_err.to_string().contains("unknown key ui_pages"),
        "{root_err}"
    );

    let cases = [
        ("[limits]\nmemory_mb = 4\nextra = 1\n", "limits"),
        (
            "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\nextra = 1\n",
            "events",
        ),
        (
            "[[exports]]\nname = \"count\"\nside = \"server\"\nextra = 1\n",
            "exports",
        ),
        ("[[commands]]\nname = \"phone\"\nextra = 1\n", "commands"),
        (
            "[[ui_callbacks]]\nname = \"close\"\ndirection = \"page_to_script\"\nextra = 1\n",
            "ui_callbacks",
        ),
    ];
    for (extra, key) in cases {
        let err = Manifest::parse(&base(extra)).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("unknown key extra"), "{key}: {message}");
        assert!(message.contains(key), "{key}: {message}");
    }
}

#[test]
fn capability_spellings_match_wit_capabilities_toml() {
    let text = include_str!("../../../../../wit/capabilities.toml");
    // The host asks for this one only for a secret convar, so no function is listed with it.
    let mut from_wit = BTreeSet::from(["convar.read".to_owned()]);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((_, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if value != "none" {
            from_wit.insert(value.to_owned());
        }
    }
    let declared: BTreeSet<String> = CAPABILITY_NAMES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(from_wit, declared);
}
