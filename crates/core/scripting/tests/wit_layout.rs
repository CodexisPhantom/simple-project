//! Layout checks for the `wit/api` package (M6-001).
//!
//! Every failure message names the file, and the function where relevant.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const EXPECTED_FILES: [&str; 16] = [
    "world.wit",
    "types.wit",
    "resources.wit",
    "events.wit",
    "exports.wit",
    "commands.wit",
    "players.wit",
    "entities.wit",
    "server-entities.wit",
    "timers.wit",
    "state-bags.wit",
    "kvp.wit",
    "convars.wit",
    "log.wit",
    "ui.wit",
    "handlers.wit",
];

const EXPECTED_HANDLERS: [&str; 6] = [
    "on-start",
    "on-stop",
    "on-tick",
    "on-event",
    "on-command",
    "on-export",
];

const EXPECTED_ENTITIES: [&str; 15] = [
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
    "spawn-status",
    "delete",
    "invoke-native",
];

const EXPECTED_UI: [&str; 4] = ["send", "register-callback", "set-focus", "set-page-visible"];

fn workspace_root() -> PathBuf {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if dir.join("wit/api/world.wit").is_file() {
            return dir;
        }
        assert!(
            dir.pop(),
            "wit/api/world.wit not found above CARGO_MANIFEST_DIR"
        );
    }
}

fn api_dir() -> PathBuf {
    workspace_root().join("wit/api")
}

fn read(file: &str) -> String {
    let path = api_dir().join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read wit/api/{file}: {e}"))
}

/// Split file text into statements at `;`, keeping 1-based start line numbers.
fn statements(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut stmt_start = 1usize;
    let mut in_stmt = false;
    for (lineno, line) in (1usize..).zip(text.lines()) {
        if !in_stmt && !line.trim().is_empty() {
            stmt_start = lineno;
            in_stmt = true;
        }
        current.push_str(line);
        current.push('\n');
        // A pure comment line never terminates a statement: `///` docs may
        // hold `;` without ending the function statement below them.
        let is_comment = line.trim_start().starts_with("//");
        if !is_comment && line.contains(';') {
            // One accumulation is one statement: never re-split at `;`
            // (a `///` doc may hold one without ending the statement).
            if !current.trim().is_empty() {
                out.push((stmt_start, current.clone()));
            }
            current = String::new();
            in_stmt = false;
        }
    }
    let rest = current.trim().to_string();
    if !rest.is_empty() {
        out.push((stmt_start, rest));
    }
    out
}

/// The function name of a `name: func(` statement, or `None`.
fn function_name(stmt: &str) -> Option<String> {
    // Scan line by line so `:` inside `///` docs cannot shadow the name;
    // the definition line is the first non-comment line shaped `name: ...func(`.
    for line in stmt.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if let Some(colon) = t.find(':') {
            let name = t[..colon].trim();
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && t[colon..].contains("func(")
            {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Declared type names (`type`/`record`/`variant`/`enum` <name>) in one file.
fn declared_type_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (_, stmt) in statements(text) {
        for line in stmt.lines() {
            let t = line.trim();
            if t.starts_with("//") {
                continue;
            }
            for keyword in ["type ", "record ", "variant ", "enum "] {
                if let Some(rest) = t.strip_prefix(keyword) {
                    let name = rest
                        .trim()
                        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
                        .next()
                        .unwrap_or("");
                    if !name.is_empty() {
                        names.push(name.to_string());
                    }
                    break;
                }
            }
        }
    }
    names
}

/// Map of interface -> function names declared in one interface file.
fn interface_functions(file: &str, text: &str) -> (String, Vec<String>) {
    let mut interface = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("interface ") {
            interface = rest.trim_end_matches('{').trim().to_string();
        }
    }
    assert!(
        !interface.is_empty(),
        "wit/api/{file}: no `interface` declaration found"
    );
    let mut fns = Vec::new();
    for (_, stmt) in statements(text) {
        if let Some(name) = function_name(&stmt) {
            fns.push(name);
        }
    }
    (interface, fns)
}

/// Whether the function definition in `stmt` has a `///` doc directly above it.
fn has_doc(stmt: &str, name: &str) -> bool {
    let lines: Vec<&str> = stmt.lines().collect();
    let pos = lines.iter().position(|l| {
        let t = l.trim();
        !t.starts_with('/')
            && t.starts_with(name)
            && t[name.len()..].trim_start().starts_with(':')
            && t.contains("func(")
    });
    let Some(pos) = pos else {
        return false;
    };
    let mut i = pos;
    while i > 0 {
        i -= 1;
        let t = lines[i].trim();
        if t.is_empty() {
            continue;
        }
        return t.starts_with("///");
    }
    false
}

fn parse_worlds(text: &str) -> BTreeMap<String, (Vec<String>, Vec<String>)> {
    let mut worlds: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("world ") {
            let name = rest.trim_end_matches('{').trim().to_string();
            current = Some(name.clone());
            worlds.entry(name).or_default();
        } else if t == "}" {
            current = None;
        } else if let Some(world) = current.as_ref() {
            let entry = worlds.get_mut(world).unwrap();
            if let Some(name) = t.strip_prefix("import ") {
                entry.0.push(name.trim_end_matches(';').trim().to_string());
            } else if let Some(name) = t.strip_prefix("export ") {
                entry.1.push(name.trim_end_matches(';').trim().to_string());
            }
        }
    }
    worlds
}

/// Parse a `[interface.x]` TOML map of `name = "value"` lines.
fn parse_toml(path: &str) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(workspace_root().join(path))
        .unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let mut map = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1]
                .trim()
                .strip_prefix("interface.")
                .unwrap_or_else(|| panic!("{path}: unexpected section {t}"))
                .to_string();
            continue;
        }
        let eq = t
            .find('=')
            .unwrap_or_else(|| panic!("{path}: line without `=`: {t}"));
        let key = t[..eq].trim();
        let value = t[eq + 1..].trim().trim_matches('"').to_string();
        assert!(!section.is_empty(), "{path}: entry outside a section: {t}");
        map.insert(format!("{section}.{key}"), value);
    }
    map
}

fn all_functions() -> BTreeMap<String, Vec<String>> {
    let mut map = BTreeMap::new();
    for file in EXPECTED_FILES {
        if file == "world.wit" || file == "types.wit" {
            continue;
        }
        let text = read(file);
        let (interface, fns) = interface_functions(file, &text);
        map.insert(interface, fns);
    }
    map
}

#[test]
fn exactly_one_package_declaration_in_world_wit() {
    let mut package_files = Vec::new();
    for file in EXPECTED_FILES {
        let text = read(file);
        let count = text
            .lines()
            .filter(|l| l.trim_start().starts_with("package "))
            .count();
        if count > 0 {
            package_files.push((file, count));
        }
    }
    assert_eq!(
        package_files,
        [("world.wit", 1)],
        "the `package` declaration must appear exactly once, in wit/api/world.wit only"
    );
}

#[test]
fn api_file_set_matches_expected() {
    let mut actual: BTreeSet<String> = BTreeSet::new();
    let entries = std::fs::read_dir(api_dir()).expect("cannot list wit/api");
    for entry in entries {
        let entry = entry.expect("cannot read wit/api entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".wit") {
            actual.insert(name);
        }
    }
    let expected: BTreeSet<String> = EXPECTED_FILES.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        actual, expected,
        "wit/api/*.wit filename set differs from the expected 16 files"
    );
}

#[test]
fn schema_version_matches_package_version() {
    let world = read("world.wit");
    let package_line = world
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("package "))
        .expect("wit/api/world.wit: no `package` line");
    let version = package_line
        .rsplit('@')
        .next()
        .expect("package line has no @version")
        .trim_end_matches(';')
        .trim();
    let schema = std::fs::read_to_string(workspace_root().join("wit/schema-version"))
        .expect("cannot read wit/schema-version");
    assert_eq!(
        schema.trim(),
        version,
        "wit/schema-version must equal the package version from wit/api/world.wit"
    );
}

#[test]
fn worlds_import_only_package_interfaces() {
    let world = read("world.wit");
    let worlds = parse_worlds(&world);
    assert!(
        worlds.contains_key("server") && worlds.contains_key("client"),
        "wit/api/world.wit: must declare `world server` and `world client`"
    );
    let interfaces: BTreeSet<String> = EXPECTED_FILES
        .iter()
        .map(|f| f.trim_end_matches(".wit").to_string())
        .filter(|n| n != "world")
        .collect();
    for (name, (imports, exports)) in &worlds {
        for iface in imports.iter().chain(exports.iter()) {
            assert!(
                interfaces.contains(iface),
                "wit/api/world.wit: world `{name}` references `{iface}`, not a package interface"
            );
        }
    }
    let (server_imports, server_exports) = &worlds["server"];
    let actual_server_imports: BTreeSet<&str> = server_imports.iter().map(String::as_str).collect();
    let expected_server_imports: BTreeSet<&str> = [
        "types",
        "log",
        "resources",
        "events",
        "exports",
        "commands",
        "players",
        "entities",
        "server-entities",
        "timers",
        "state-bags",
        "kvp",
        "convars",
    ]
    .into_iter()
    .collect();
    assert_eq!(
        actual_server_imports, expected_server_imports,
        "wit/api/world.wit: server world imports must match the §2.2 draft set exactly"
    );
    let actual_server_exports: BTreeSet<&str> = server_exports.iter().map(String::as_str).collect();
    assert_eq!(
        actual_server_exports,
        BTreeSet::from(["handlers"]),
        "wit/api/world.wit: server world must export exactly handlers"
    );
    let (client_imports, client_exports) = &worlds["client"];
    let actual_client_imports: BTreeSet<&str> = client_imports.iter().map(String::as_str).collect();
    let expected_client_imports: BTreeSet<&str> = [
        "types",
        "log",
        "resources",
        "events",
        "exports",
        "commands",
        "players",
        "entities",
        "timers",
        "state-bags",
        "convars",
        "ui",
    ]
    .into_iter()
    .collect();
    assert_eq!(
        actual_client_imports, expected_client_imports,
        "wit/api/world.wit: client world imports must match the §2.2 draft set exactly"
    );
    let actual_client_exports: BTreeSet<&str> = client_exports.iter().map(String::as_str).collect();
    assert_eq!(
        actual_client_exports,
        BTreeSet::from(["handlers"]),
        "wit/api/world.wit: client world must export exactly handlers"
    );
}

#[test]
fn handlers_declare_exactly_the_six_entry_points() {
    let fns = &all_functions()["handlers"];
    let actual: BTreeSet<&str> = fns.iter().map(String::as_str).collect();
    let expected: BTreeSet<&str> = EXPECTED_HANDLERS.into_iter().collect();
    assert_eq!(
        actual, expected,
        "wit/api/handlers.wit: must declare exactly the six host-to-guest entry points"
    );
}

#[test]
fn entities_declare_exactly_the_fifteen_client_functions() {
    let fns = &all_functions()["entities"];
    let actual: BTreeSet<&str> = fns.iter().map(String::as_str).collect();
    let expected: BTreeSet<&str> = EXPECTED_ENTITIES.into_iter().collect();
    assert_eq!(
        actual, expected,
        "wit/api/entities.wit: must declare exactly the 15 client functions"
    );
}

#[test]
fn server_entities_create_delete_and_ui_four() {
    let text = read("server-entities.wit");
    assert!(
        text.contains("create: func(") && text.contains("result<entity-id, host-error>"),
        "wit/api/server-entities.wit: create must return result<entity-id, host-error>"
    );
    assert!(
        text.contains("delete: func(entity: entity-id)"),
        "wit/api/server-entities.wit: delete must take an entity-id"
    );
    let fns = &all_functions()["ui"];
    let actual: BTreeSet<&str> = fns.iter().map(String::as_str).collect();
    let expected: BTreeSet<&str> = EXPECTED_UI.into_iter().collect();
    assert_eq!(
        actual, expected,
        "wit/api/ui.wit: must declare exactly its four draft functions"
    );
}

#[test]
fn every_function_has_a_doc_comment() {
    for file in EXPECTED_FILES {
        if file == "world.wit" || file == "types.wit" {
            continue;
        }
        let text = read(file);
        for (start, stmt) in statements(&text) {
            if let Some(name) = function_name(&stmt) {
                assert!(
                    has_doc(&stmt, &name),
                    "wit/api/{file}:{start}: function `{name}` has no `///` doc directly above it"
                );
            }
        }
    }
}

#[test]
fn every_function_has_lua_name_and_capability_entries() {
    let fns = all_functions();
    let lua = parse_toml("wit/lua-names.toml");
    let caps = parse_toml("wit/capabilities.toml");
    for (interface, names) in &fns {
        for name in names {
            let key = format!("{interface}.{name}");
            assert!(
                lua.contains_key(&key),
                "wit/lua-names.toml: missing entry for `{key}`"
            );
            assert!(
                caps.contains_key(&key),
                "wit/capabilities.toml: missing entry for `{key}`"
            );
        }
    }
}

#[test]
fn no_name_mentions_lua_and_no_resource_handles() {
    for file in EXPECTED_FILES {
        if file == "world.wit" {
            continue;
        }
        let text = read(file);
        let (interface, fns) = interface_functions(file, &text);
        for name in fns {
            assert!(
                !name.to_lowercase().contains("lua") && !name.to_lowercase().contains("mlua"),
                "wit/api/{file}: function name `{name}` mentions lua/mlua"
            );
        }
        assert!(
            !interface.to_lowercase().contains("lua") && !interface.to_lowercase().contains("mlua"),
            "wit/api/{file}: interface name mentions lua/mlua"
        );
        for name in declared_type_names(&text) {
            assert!(
                !name.to_lowercase().contains("lua") && !name.to_lowercase().contains("mlua"),
                "wit/api/{file}: type name `{name}` mentions lua/mlua"
            );
        }
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("///") || t.starts_with("//") {
                continue;
            }
            assert!(
                !t.starts_with("resource "),
                "wit/api/{file}: WIT `resource` handle declaration is forbidden: {t}"
            );
        }
    }
    let types = read("types.wit");
    for name in declared_type_names(&types) {
        assert!(
            !name.to_lowercase().contains("lua") && !name.to_lowercase().contains("mlua"),
            "wit/api/types.wit: type name `{name}` mentions lua/mlua"
        );
    }
}

#[test]
fn entity_kind_has_ped_and_vehicle_only() {
    let text = read("types.wit");
    let start = text
        .find("enum entity-kind")
        .expect("wit/api/types.wit: no `enum entity-kind`");
    let end = text[start..]
        .find('}')
        .expect("wit/api/types.wit: unterminated entity-kind enum");
    let body: String = text[start..start + end]
        .lines()
        .filter(|l| {
            let t = l.trim();
            !(t.starts_with("///") || t.starts_with("//"))
        })
        .collect();
    assert!(
        body.contains("ped"),
        "wit/api/types.wit: entity-kind must contain ped"
    );
    assert!(
        body.contains("vehicle"),
        "wit/api/types.wit: entity-kind must contain vehicle"
    );
    assert!(
        !body.contains("object"),
        "wit/api/types.wit: entity-kind must not contain object in v1"
    );
}

#[test]
fn capability_spellings_for_ui_and_ace_check() {
    let caps = parse_toml("wit/capabilities.toml");
    for name in EXPECTED_UI {
        let key = format!("ui.{name}");
        assert_eq!(
            caps.get(&key).map(String::as_str),
            Some("ui.page"),
            "wit/capabilities.toml: `{key}` must map to ui.page"
        );
    }
    assert_eq!(
        caps.get("players.is-player-ace-allowed")
            .map(String::as_str),
        Some("players.read"),
        "wit/capabilities.toml: players.is-player-ace-allowed must map to players.read"
    );
    for (key, expected) in [
        ("entities.coords", "game.read"),
        ("server-entities.create", "game.spawn"),
        ("kvp.get", "kvp.read"),
        ("kvp.set", "kvp.write"),
    ] {
        assert_eq!(
            caps.get(key).map(String::as_str),
            Some(expected),
            "wit/capabilities.toml: `{key}` must map to {expected}"
        );
    }
    let lua = parse_toml("wit/lua-names.toml");
    for (path, map) in [
        ("wit/capabilities.toml", &caps),
        ("wit/lua-names.toml", &lua),
    ] {
        for (key, value) in map {
            assert!(
                !value.trim().is_empty(),
                "{path}: entry `{key}` has an empty value"
            );
        }
    }
}
