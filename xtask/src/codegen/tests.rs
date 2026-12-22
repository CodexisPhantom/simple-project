//! What the generated files have to say, over the real package and over changed copies of it.

use std::path::Path;

use super::golden::GeneratedFile;
use super::lua_names::NameMap;
use super::source::{Source, capability_variant, functions, snake};
use super::wit_model::tests::{fixture, read, validate_root, write};
use super::{render, repo_root, wit_model};

fn render_root(root: &Path) -> Vec<GeneratedFile> {
    let model = wit_model::parse(root).expect("package");
    let capabilities = NameMap::load(root, "wit/capabilities.toml").expect("capabilities");
    let names = NameMap::load(root, "wit/lua-names.toml").expect("names");
    render(&model, &capabilities, &names)
}

fn contents<'a>(files: &'a [GeneratedFile], end: &str) -> &'a str {
    let file = files.iter().find(|file| file.path.ends_with(end));
    &file.unwrap_or_else(|| panic!("no {end}")).contents
}

/// Adds `text` in front of the last brace of an interface.
fn extend(root: &Path, relative: &str, text: &str) {
    let wit = read(root, relative);
    let end = wit.rfind('}').expect("an interface");
    write(root, relative, &format!("{}{text}\n}}\n", &wit[..end]));
}

/// The findings a changed package ends in.
fn findings(root: &Path) -> Vec<String> {
    let findings = validate_root(root).expect_err("the change is wrong");
    findings.iter().map(ToString::to_string).collect()
}

#[test]
fn every_function_checks_its_capability_before_anything_else() {
    let root = repo_root();
    let model = wit_model::parse(&root).expect("package");
    let capabilities = NameMap::load(&root, "wit/capabilities.toml").expect("capabilities");
    let names = NameMap::load(&root, "wit/lua-names.toml").expect("names");
    let source = Source::new(&model, &capabilities, &names);
    let files = render(&model, &capabilities, &names);

    let mut checked = 0;
    for interface in source.interfaces() {
        let module = format!("/generated/{}.rs", snake(&interface.name));
        let glue = contents(&files, &module);
        let functions = functions(interface);
        // One besides them installs them.
        assert_eq!(glue.matches("\nfn ").count(), functions.len(), "{module}");
        for function in functions {
            let head = format!("\nfn {}(", snake(&function.name));
            let body = glue.split_once(&head).expect("a function").1;
            let body = body.split_once("\n}\n").expect("its end").0;
            let first = body.lines().nth(1).expect("a line").trim();
            let check = source
                .capability(interface, function)
                .map(|it| format!("call.needs(Capability::{})?;", capability_variant(it)));
            match check {
                Some(check) => assert_eq!(first, check, "{module}{head}"),
                None => assert!(!body.contains("call.needs"), "{module}{head}"),
            }
            checked += 1;
        }
    }
    assert_eq!(
        checked, 65,
        "count the new function in, or find the lost one"
    );
}

#[test]
fn a_member_has_the_name_the_table_gives_it() {
    let fixture = fixture("member-name");
    let root = &fixture.root;
    let wit = "wit/api/server-entities.wit";
    let with_field = read(root, wit).replace("heading: f32,", "heading: f32,\n    ped-type: u8,");
    write(root, wit, &with_field);
    let same = read(root, "wit/api/entities.wit");
    let same = same.replace("heading: f32,", "heading: f32,\n    ped-type: u8,");
    write(root, "wit/api/entities.wit", &same);

    let found = findings(root);
    assert_eq!(found.len(), 1, "{found:?}");
    let message = "member `spawn-request.ped-type` has no name in a [type.spawn-request] table";
    assert!(found[0].contains(message), "{found:?}");

    let names = read(root, "wit/lua-names.toml");
    let named = format!("{names}\n[type.spawn-request]\nped-type = \"pedType\"\n");
    write(root, "wit/lua-names.toml", &named);
    validate_root(root).expect("now it has one");
    let files = render_root(root);
    let types = contents(&files, "/generated/types.rs");
    assert!(types.contains("ped_type: u8 = \"pedType\","), "{types}");
    let stub = contents(&files, "sixm-server.d.luau");
    assert!(stub.contains("heading: number, pedType: integer }"));
}

#[test]
fn a_name_for_no_member_is_a_finding() {
    let fixture = fixture("no-member");
    let names = read(&fixture.root, "wit/lua-names.toml");
    let named = format!("{names}\n[type.receipt]\nlost = \"lost\"\n");
    write(&fixture.root, "wit/lua-names.toml", &named);
    let found = findings(&fixture.root);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ends_with("entry `receipt.lost` has no WIT type member"));
}

#[test]
fn one_name_for_two_shapes_is_a_finding() {
    let fixture = fixture("two-shapes");
    extend(
        &fixture.root,
        "wit/api/timers.wit",
        "    type export-id = u64;",
    );
    let found = findings(&fixture.root);
    assert_eq!(found.len(), 1, "{found:?}");
    let message = "type `export-id` differs from the one at wit/api/exports.wit:";
    assert!(found[0].contains(message), "{found:?}");
}

#[test]
fn a_type_no_script_value_becomes_is_a_finding() {
    let fixture = fixture("no-conversion");
    let root = &fixture.root;
    let function = "    /// Changes something.\n    tweak: func(how: tweaks, letter: char) \
                    -> result<_, string>;\n    flags tweaks { a, b }";
    extend(root, "wit/api/kvp.wit", function);
    for (path, value) in [
        ("wit/capabilities.toml", "none"),
        ("wit/lua-names.toml", "Tweak"),
    ] {
        let text = read(root, path);
        let line = format!("[interface.kvp]\ntweak = \"{value}\"");
        write(root, path, &text.replace("[interface.kvp]", &line));
    }
    let found = findings(root).join("\n");
    for message in [
        "type `tweaks` has no conversion to a script value",
        "function `kvp.tweak` uses Char, which has no conversion",
        "function `kvp.tweak` must fail with `host-error`",
    ] {
        assert!(found.contains(message), "{message}: {found}");
    }
}

#[test]
fn a_side_has_the_functions_of_its_world() {
    let files = render_root(&repo_root());
    let server = contents(&files, "sixm-server.d.luau");
    let client = contents(&files, "sixm-client.d.luau");
    // The glue waits for the game of a player, so both sides get the entity itself.
    for stub in [server, client] {
        for name in ["CreatePed", "CreateVehicle"] {
            let line = format!("declare function {name}(request: SpawnRequest): EntityId");
            assert_eq!(stub.matches(&line).count(), 1, "{name}");
        }
        assert!(stub.contains("export type SpawnRequest = { kind: EntityKind?, "));
    }
    for (stub, name) in [(server, "GetResourceKvp"), (client, "SendNUIMessage")] {
        let line = format!("declare function {name}(");
        assert_eq!(stub.matches(&line).count(), 1, "{name}");
    }
    assert!(!client.contains("ResourceKvp") && !server.contains("SendNUIMessage"));
    for stub in [server, client] {
        // Called to offer a function, and indexed to call one.
        let exports =
            "declare exports: ((name: string, handler: Handler | HandlerId) -> ExportId) &";
        assert!(stub.contains(exports), "{stub}");
    }
}
