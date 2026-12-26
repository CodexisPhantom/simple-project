//! Layout, metadata and naming checks for the WIT package under `wit/`.

use std::collections::BTreeSet;
use std::fs;

mod support;

use support::{
    EXPECTED_INTERFACES, KNOWN_CAPABILITIES, PACKAGE_DECLARATION, PACKAGE_VERSION, block_after,
    code_without_comments, interface_map, load_wit_files, normalized_whitespace, parse_name_map,
    repo_root, world_map,
};

#[test]
fn only_world_wit_declares_package() {
    let root = repo_root();
    let files = load_wit_files(&root);
    let world_path = "wit/api/world.wit";
    let mut found_world = false;

    for file in &files {
        if file.path == world_path {
            found_world = true;
            assert_eq!(
                file.package_lines,
                vec![(1, PACKAGE_DECLARATION.to_string())],
                "{world_path}: expected exactly the package declaration `{PACKAGE_DECLARATION}`"
            );
        } else {
            assert!(
                file.package_lines.is_empty(),
                "{}: only {world_path} may contain a package line, found {:?}",
                file.path,
                file.package_lines
            );
        }
    }

    assert!(found_world, "{world_path} is missing");
    assert!(
        !root.join("wit").join("deps").exists(),
        "wit/deps must stay absent in v1 (scripting.md §2.1)"
    );
}

#[test]
fn interfaces_and_worlds_match_layout() {
    let root = repo_root();
    let files = load_wit_files(&root);
    let interfaces = interface_map(&files);

    let expected_names: BTreeSet<&str> =
        EXPECTED_INTERFACES.iter().map(|(name, _)| *name).collect();
    let actual_names: BTreeSet<&str> = interfaces.keys().map(String::as_str).collect();
    assert_eq!(
        actual_names, expected_names,
        "interface set differs from scripting.md §2.1"
    );

    let mut expected_files: BTreeSet<String> = BTreeSet::from(["wit/api/world.wit".to_string()]);
    for (name, _) in EXPECTED_INTERFACES {
        let file_path = root.join("wit").join("api").join(format!("{name}.wit"));
        assert!(
            file_path.is_file(),
            "missing interface file wit/api/{name}.wit"
        );
        expected_files.insert(format!("wit/api/{name}.wit"));
        let (file, _) = interfaces
            .get(*name)
            .unwrap_or_else(|| panic!("interface `{name}` missing from wit/api"));
        assert_eq!(
            file.path,
            format!("wit/api/{name}.wit"),
            "interface `{name}` must be declared in wit/api/{name}.wit"
        );
    }
    let actual_files: BTreeSet<String> = files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        actual_files, expected_files,
        "files under wit/api/ differ from the layout of scripting.md §2.1"
    );

    let worlds = world_map(&files);
    let expected_worlds: BTreeSet<&str> = BTreeSet::from(["server", "client"]);
    let actual_worlds: BTreeSet<&str> = worlds.keys().map(String::as_str).collect();
    assert_eq!(actual_worlds, expected_worlds, "world set differs");

    for (name, (path, world)) in &worlds {
        for imported in &world.imports {
            assert!(
                expected_names.contains(imported.as_str()),
                "{path}: world `{name}` imports `{imported}`, which is not an interface of sixm:api"
            );
        }
        for exported in &world.exports {
            assert!(
                expected_names.contains(exported.as_str()),
                "{path}: world `{name}` exports `{exported}`, which is not an interface of sixm:api"
            );
        }
    }

    let expected_server_imports: BTreeSet<&str> = BTreeSet::from([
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
    ]);
    let expected_client_imports: BTreeSet<&str> = BTreeSet::from([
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
    ]);
    for (world_name, expected_imports) in [
        ("server", &expected_server_imports),
        ("client", &expected_client_imports),
    ] {
        let (path, world) = worlds
            .get(world_name)
            .unwrap_or_else(|| panic!("world `{world_name}` is missing"));
        let imports: BTreeSet<&str> = world.imports.iter().map(String::as_str).collect();
        assert_eq!(
            &imports, expected_imports,
            "{path}: world `{world_name}` imports differ from scripting.md §2.2"
        );
        let exports: BTreeSet<&str> = world.exports.iter().map(String::as_str).collect();
        assert_eq!(
            exports,
            BTreeSet::from(["handlers"]),
            "{path}: world `{world_name}` must export only `handlers`"
        );
    }
}

#[test]
fn handlers_declares_entry_points_and_callback_dispatch() {
    let root = repo_root();
    let files = load_wit_files(&root);
    let interfaces = interface_map(&files);
    let (path, handlers) = interfaces
        .get("handlers")
        .unwrap_or_else(|| panic!("wit/api/handlers.wit is missing"));
    let actual: BTreeSet<&str> = handlers
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect();
    let expected = BTreeSet::from([
        "on-start",
        "on-stop",
        "on-tick",
        "on-event",
        "on-command",
        "on-export",
        "on-callback",
    ]);
    assert_eq!(
        actual, expected,
        "{}: `handlers` must declare the lifecycle entry points and callback dispatcher",
        path.path
    );
}

#[test]
fn every_function_has_doc_and_metadata() {
    let root = repo_root();
    let files = load_wit_files(&root);
    let interfaces = interface_map(&files);
    let capabilities = parse_name_map(&root, "wit/capabilities.toml");
    let lua_names = parse_name_map(&root, "wit/lua-names.toml");
    let mut declared = BTreeSet::new();

    for (interface_name, expected_functions) in EXPECTED_INTERFACES {
        let (file, interface) = interfaces
            .get(*interface_name)
            .unwrap_or_else(|| panic!("interface `{interface_name}` is missing from wit/api"));
        let actual: BTreeSet<&str> = interface
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect();
        let expected: BTreeSet<&str> = expected_functions.iter().copied().collect();
        if let Some(missing) = expected.difference(&actual).next() {
            panic!(
                "{}: interface `{interface_name}` is missing function `{missing}`",
                file.path
            );
        }
        if let Some(extra) = actual.difference(&expected).next() {
            panic!(
                "{}: interface `{interface_name}` declares unexpected function `{extra}`",
                file.path
            );
        }

        for function in &interface.functions {
            let key = (interface_name.to_string(), function.name.clone());
            declared.insert(key.clone());
            assert!(
                function.documented,
                "{}:{}: function `{interface_name}.{}` has no /// doc comment",
                file.path, function.line, function.name
            );

            let Some(capability) = capabilities.get(&key) else {
                panic!(
                    "wit/capabilities.toml: missing capability line for function `{interface_name}.{}` (declared in {}:{})",
                    function.name, file.path, function.line
                );
            };
            assert!(
                KNOWN_CAPABILITIES.contains(&capability.as_str()),
                "wit/capabilities.toml: function `{interface_name}.{}` has unknown capability `{capability}`",
                function.name
            );

            let Some(lua_name) = lua_names.get(&key) else {
                panic!(
                    "wit/lua-names.toml: missing Lua name for function `{interface_name}.{}` (declared in {}:{})",
                    function.name, file.path, function.line
                );
            };
            assert!(
                !lua_name.is_empty(),
                "wit/lua-names.toml: function `{interface_name}.{}` has an empty Lua name",
                function.name
            );
            if *interface_name == "handlers" {
                assert_eq!(
                    lua_name, "none",
                    "wit/lua-names.toml: handler `{interface_name}.{}` has no Lua global and must map to `none`",
                    function.name
                );
            } else {
                assert_ne!(
                    lua_name, "none",
                    "wit/lua-names.toml: function `{interface_name}.{}` must have a Lua name",
                    function.name
                );
            }
        }
    }

    for (interface_name, function_name) in capabilities.keys() {
        assert!(
            declared.contains(&(interface_name.clone(), function_name.clone())),
            "wit/capabilities.toml: entry `{interface_name}.{function_name}` has no WIT function"
        );
    }
    for (interface_name, function_name) in lua_names.keys() {
        assert!(
            declared.contains(&(interface_name.clone(), function_name.clone())),
            "wit/lua-names.toml: entry `{interface_name}.{function_name}` has no WIT function"
        );
    }

    let used_capabilities: BTreeSet<&str> = capabilities
        .values()
        .map(String::as_str)
        .filter(|name| *name != "none")
        // The host asks for this one, and only for a secret convar.
        .chain(["convar.read"])
        .collect();
    let expected_capabilities: BTreeSet<&str> = KNOWN_CAPABILITIES
        .iter()
        .copied()
        .filter(|name| *name != "none")
        .collect();
    assert_eq!(
        used_capabilities, expected_capabilities,
        "wit/capabilities.toml must use every named capability of scripting.md §5"
    );
}

#[test]
fn names_avoid_lua_and_resource_handles() {
    let root = repo_root();
    let files = load_wit_files(&root);

    for file in &files {
        for name in file.interfaces.keys() {
            assert!(
                !name.to_ascii_lowercase().contains("lua"),
                "{}: interface name `{name}` must not mention Lua",
                file.path
            );
        }
        for name in &file.type_names {
            assert!(
                !name.to_ascii_lowercase().contains("lua"),
                "{}: type name `{name}` must not mention Lua",
                file.path
            );
        }
        for interface in file.interfaces.values() {
            for function in &interface.functions {
                assert!(
                    !function.name.to_ascii_lowercase().contains("lua"),
                    "{}:{}: function name `{}` must not mention Lua",
                    file.path,
                    function.line,
                    function.name
                );
            }
        }
        if let Some((line, name)) = file.resource_handles.first() {
            panic!(
                "{}:{line}: WIT `resource` handle `{name}` is forbidden where a plain integer will do",
                file.path
            );
        }
    }
}

#[test]
fn entities_and_server_entities_shapes() {
    let root = repo_root();
    let files = load_wit_files(&root);
    let interfaces = interface_map(&files);

    let (entities_path, entities) = interfaces
        .get("entities")
        .unwrap_or_else(|| panic!("wit/api/entities.wit is missing"));
    assert_eq!(
        entities.functions.len(),
        15,
        "{}: `entities` must declare the 15 client functions",
        entities_path.path
    );
    let entities_code = code_without_comments(&root, &entities_path.path);
    let spawn_status = block_after(&entities_code, "variant spawn-status", &entities_path.path);
    let spawn_status = normalized_whitespace(spawn_status);
    assert!(
        spawn_status.contains("ready(u32)"),
        "{}: spawn-status.ready must carry a game-local u32 handle",
        entities_path.path
    );
    assert!(
        !spawn_status.contains("ready(entity-id)"),
        "{}: spawn-status.ready must not carry an entity-id",
        entities_path.path
    );

    let (server_path, server_entities) = interfaces
        .get("server-entities")
        .unwrap_or_else(|| panic!("wit/api/server-entities.wit is missing"));
    let server_functions: BTreeSet<&str> = server_entities
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect();
    assert_eq!(
        server_functions,
        BTreeSet::from(["create", "delete", "player-ped", "player-vehicle"]),
        "{}: `server-entities` must declare these",
        server_path.path
    );
    let server_code = normalized_whitespace(&code_without_comments(&root, &server_path.path));
    assert!(
        server_code
            .contains("create: func(request: create-request) -> result<entity-id, host-error>;"),
        "{}: server-entities.create must return the server entity-id",
        server_path.path
    );
    assert!(
        server_code.contains("delete: func(entity: entity-id) -> result<_, host-error>;"),
        "{}: server-entities.delete must take an entity-id",
        server_path.path
    );

    let types_code = code_without_comments(&root, "wit/api/types.wit");
    let entity_kind = normalized_whitespace(block_after(
        &types_code,
        "enum entity-kind",
        "wit/api/types.wit",
    ));
    let arms: Vec<&str> = entity_kind
        .split(',')
        .map(str::trim)
        .filter(|arm| !arm.is_empty())
        .collect();
    assert_eq!(
        arms,
        vec!["ped", "vehicle"],
        "wit/api/types.wit: entity-kind must be ped/vehicle only in v1"
    );
}

#[test]
fn schema_version_matches_package() {
    let root = repo_root();
    let schema_version = fs::read_to_string(root.join("wit").join("schema-version"))
        .expect("reading wit/schema-version")
        .trim()
        .to_string();
    assert_eq!(
        schema_version, PACKAGE_VERSION,
        "wit/schema-version must match the WIT package version"
    );
    let world = fs::read_to_string(root.join("wit").join("api").join("world.wit"))
        .expect("reading wit/api/world.wit");
    assert!(
        world.contains(PACKAGE_DECLARATION),
        "wit/api/world.wit must declare `{PACKAGE_DECLARATION}`"
    );
}
