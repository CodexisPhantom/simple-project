//! Parsing helpers for the `wit_layout` integration test.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const PACKAGE_DECLARATION: &str = "package sixm:api@0.1.0;";
pub(crate) const PACKAGE_VERSION: &str = "0.1.0";

pub(crate) const EXPECTED_INTERFACES: &[(&str, &[&str])] = &[
    ("types", &[]),
    ("log", &["print", "write"]),
    (
        "resources",
        &[
            "get-current-name",
            "get-state",
            "get-all",
            "load-file",
            "ensure",
            "start",
            "stop",
            "restart",
        ],
    ),
    (
        "events",
        &[
            "register-net-event",
            "add-handler",
            "remove-handler",
            "trigger-local",
            "trigger-server-event",
            "trigger-client-event",
        ],
    ),
    ("exports", &["register", "call"]),
    ("commands", &["register", "execute", "suggest"]),
    (
        "players",
        &[
            "get-all",
            "name",
            "ping",
            "routing-bucket",
            "set-routing-bucket",
            "kick",
            "ban",
            "unban",
            "is-player-ace-allowed",
        ],
    ),
    (
        "entities",
        &[
            "player-position",
            "coords",
            "set-coords",
            "heading",
            "set-heading",
            "velocity",
            "health",
            "set-health",
            "player-ped",
            "player-vehicle",
            "put-in-vehicle",
            "spawn",
            "get-spawn-status",
            "delete",
            "invoke-native",
        ],
    ),
    (
        "server-entities",
        &["create", "delete", "player-ped", "player-vehicle"],
    ),
    (
        "timers",
        &[
            "create-thread",
            "wait",
            "set-timeout",
            "clear-timeout",
            "now",
        ],
    ),
    ("state-bags", &["get", "keys", "set"]),
    ("kvp", &["get", "set", "delete"]),
    ("convars", &["get", "get-int", "set", "set-replicated"]),
    (
        "ui",
        &["send", "register-callback", "set-focus", "set-page-visible"],
    ),
    (
        "handlers",
        &[
            "on-start",
            "on-stop",
            "on-tick",
            "on-event",
            "on-command",
            "on-export",
            "on-callback",
        ],
    ),
];

pub(crate) const KNOWN_CAPABILITIES: &[&str] = &[
    "none",
    "game.read",
    "game.write",
    "game.spawn",
    "game.native",
    "statebag.read",
    "statebag.write",
    "players.read",
    "players.admin",
    "players.ban",
    "routing.bucket",
    "convar.read",
    "convar.write",
    "resources.manage",
    "kvp.read",
    "kvp.write",
    "ui.page",
    "net.trigger",
];

#[derive(Default)]
pub(crate) struct ParsedWit {
    pub(crate) path: String,
    pub(crate) package_lines: Vec<(usize, String)>,
    pub(crate) interfaces: BTreeMap<String, WitInterface>,
    pub(crate) worlds: BTreeMap<String, WitWorld>,
    pub(crate) type_names: Vec<String>,
    pub(crate) resource_handles: Vec<(usize, String)>,
}

#[derive(Default)]
pub(crate) struct WitInterface {
    pub(crate) functions: Vec<WitFunction>,
}

pub(crate) struct WitFunction {
    pub(crate) name: String,
    pub(crate) line: usize,
    pub(crate) documented: bool,
}

#[derive(Default)]
pub(crate) struct WitWorld {
    pub(crate) imports: Vec<String>,
    pub(crate) exports: Vec<String>,
}

pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("sixm-scripting lives at <root>/crates/core/scripting")
        .to_path_buf()
}

pub(crate) fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

pub(crate) fn load_wit_files(root: &Path) -> Vec<ParsedWit> {
    let dir = root.join("wit").join("api");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("reading {}: {error}", dir.display()))
        .map(|entry| entry.expect("reading wit/api entry").path())
        .filter(|path| path.extension() == Some(OsStr::new("wit")))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no .wit files under {}", dir.display());
    paths
        .into_iter()
        .map(|path| {
            let rel = relative(root, &path);
            let text =
                fs::read_to_string(&path).unwrap_or_else(|error| panic!("reading {rel}: {error}"));
            parse_wit(&rel, &text)
        })
        .collect()
}

pub(crate) fn strip_line_comment(line: &str) -> &str {
    match line.find("//") {
        Some(index) => &line[..index],
        None => line,
    }
}

pub(crate) fn leading_ident(text: &str) -> Option<&str> {
    let end = text
        .char_indices()
        .find(|(_, ch)| !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-'))
        .map_or(text.len(), |(index, _)| index);
    if end == 0 { None } else { Some(&text[..end]) }
}

pub(crate) fn parse_wit(path: &str, text: &str) -> ParsedWit {
    let mut parsed = ParsedWit {
        path: path.to_string(),
        ..ParsedWit::default()
    };
    let mut depth: i32 = 0;
    let mut current_interface: Option<String> = None;
    let mut current_world: Option<String> = None;
    let mut doc_pending = false;

    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let trimmed = raw.trim();
        if trimmed.starts_with("///") {
            doc_pending = true;
            continue;
        }
        if trimmed.starts_with("//") || trimmed.is_empty() {
            doc_pending = false;
            continue;
        }
        let code_trimmed = strip_line_comment(raw).trim();
        if code_trimmed.is_empty() {
            doc_pending = false;
            continue;
        }

        if code_trimmed.starts_with("package ") {
            parsed
                .package_lines
                .push((line_no, code_trimmed.to_string()));
        }

        let opens = i32::try_from(code_trimmed.matches('{').count()).expect("brace count fits i32");
        let closes =
            i32::try_from(code_trimmed.matches('}').count()).expect("brace count fits i32");

        if current_interface.is_none()
            && current_world.is_none()
            && depth == 0
            && code_trimmed.starts_with("interface ")
            && let Some((head, _)) = code_trimmed.split_once('{')
        {
            let name = head.trim_start_matches("interface").trim();
            if !name.is_empty() {
                parsed
                    .interfaces
                    .insert(name.to_string(), WitInterface::default());
                current_interface = Some(name.to_string());
            }
        } else if current_interface.is_none()
            && current_world.is_none()
            && depth == 0
            && code_trimmed.starts_with("world ")
            && let Some((head, _)) = code_trimmed.split_once('{')
        {
            let name = head.trim_start_matches("world").trim();
            if !name.is_empty() {
                parsed.worlds.insert(name.to_string(), WitWorld::default());
                current_world = Some(name.to_string());
            }
        } else if let Some(world_name) = current_world.clone() {
            if let Some(rest) = code_trimmed.strip_prefix("import ") {
                parsed
                    .worlds
                    .get_mut(&world_name)
                    .expect("current world exists")
                    .imports
                    .push(rest.trim_end_matches(';').trim().to_string());
            } else if let Some(rest) = code_trimmed.strip_prefix("export ") {
                parsed
                    .worlds
                    .get_mut(&world_name)
                    .expect("current world exists")
                    .exports
                    .push(rest.trim_end_matches(';').trim().to_string());
            }
        } else if let Some(interface_name) = current_interface.clone() {
            if let Some((keyword, rest)) = code_trimmed.split_once(' ')
                && matches!(
                    keyword,
                    "type" | "record" | "enum" | "variant" | "flags" | "resource"
                )
                && let Some(name) = rest.split_whitespace().next()
            {
                if keyword == "resource" {
                    parsed.resource_handles.push((line_no, name.to_string()));
                }
                parsed.type_names.push(name.to_string());
            }
            if let Some(function_name) = leading_ident(code_trimmed)
                && let Some(after_colon) = code_trimmed[function_name.len()..]
                    .trim_start()
                    .strip_prefix(':')
                && after_colon.trim_start().starts_with("func(")
            {
                parsed
                    .interfaces
                    .get_mut(&interface_name)
                    .expect("current interface exists")
                    .functions
                    .push(WitFunction {
                        name: function_name.to_string(),
                        line: line_no,
                        documented: doc_pending,
                    });
            }
        }

        doc_pending = false;
        depth += opens - closes;
        if depth <= 0 {
            depth = 0;
            current_interface = None;
            current_world = None;
        }
    }

    parsed
}

pub(crate) fn interface_map(files: &[ParsedWit]) -> BTreeMap<String, (&ParsedWit, &WitInterface)> {
    let mut map = BTreeMap::new();
    for file in files {
        for (name, interface) in &file.interfaces {
            if let Some((previous, _)) = map.insert(name.clone(), (file, interface)) {
                panic!(
                    "interface `{name}` declared in both {} and {}",
                    previous.path, file.path
                );
            }
        }
    }
    map
}

pub(crate) fn world_map(files: &[ParsedWit]) -> BTreeMap<String, (String, &WitWorld)> {
    let mut map = BTreeMap::new();
    for file in files {
        for (name, world) in &file.worlds {
            if let Some((other, _)) = map.insert(name.clone(), (file.path.clone(), world)) {
                panic!("world `{name}` declared in both {other} and {}", file.path);
            }
        }
    }
    map
}

pub(crate) fn strip_inline_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (index, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..index],
            _ => {}
        }
    }
    line
}

pub(crate) fn parse_name_map(root: &Path, rel: &str) -> BTreeMap<(String, String), String> {
    let path = root.join(rel);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("reading {rel}: {error}"));
    let mut map = BTreeMap::new();
    let mut section: Option<String> = None;
    let mut is_type = false;

    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = strip_inline_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            let inner = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .unwrap_or_else(|| panic!("{rel}:{line_no}: malformed section header `{line}`"));
            let Some((kind, name)) = inner.split_once('.') else {
                panic!("{rel}:{line_no}: expected `[interface.<name>]`, got `[{inner}]`");
            };
            // The names of type members are the generator's to check.
            is_type = kind == "type";
            assert!(
                is_type || kind == "interface",
                "{rel}:{line_no}: expected `[interface.<name>]`, got `[{inner}]`"
            );
            section = Some(name.trim().to_string());
            continue;
        }
        if is_type {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            panic!("{rel}:{line_no}: expected `key = \"value\"`");
        };
        let Some(section_name) = section.as_deref() else {
            panic!("{rel}:{line_no}: entry before any section");
        };
        let key = key.trim();
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_else(|| panic!("{rel}:{line_no}: value of `{key}` must be a quoted string"));
        let entry_key = (section_name.to_string(), key.to_string());
        assert!(
            map.insert(entry_key, value.to_string()).is_none(),
            "{rel}:{line_no}: duplicate entry for `{section_name}.{key}`"
        );
    }

    map
}

pub(crate) fn code_without_comments(root: &Path, rel: &str) -> String {
    let text =
        fs::read_to_string(root.join(rel)).unwrap_or_else(|error| panic!("reading {rel}: {error}"));
    text.lines()
        .map(strip_line_comment)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn normalized_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn block_after<'a>(code: &'a str, needle: &str, file: &str) -> &'a str {
    let start = code
        .find(needle)
        .unwrap_or_else(|| panic!("{file}: missing `{needle}`"))
        + needle.len();
    let rest = &code[start..];
    let open = rest
        .find('{')
        .unwrap_or_else(|| panic!("{file}: `{needle}` has no body"));
    let body = &rest[open + 1..];
    let end = body
        .find('}')
        .unwrap_or_else(|| panic!("{file}: `{needle}` body is not closed"));
    &body[..end]
}
