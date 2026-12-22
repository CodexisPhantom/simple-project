//! A new resource loads, has nothing for the lint to say, and has its types.

use std::fs;
use std::path::PathBuf;

use sixm_resources::{Manifest, ResourceName, Template, install_types, lint, load_dir, scaffold};

fn folder(tag: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("sixm-new-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    folder
}

#[test]
fn every_template_is_a_clean_resource() {
    for (tag, template) in Template::ALL {
        let root = folder(tag);
        let name = ResourceName::parse("my-first").unwrap();
        scaffold(&root, &name, template).unwrap();
        assert_eq!(Template::parse(tag), Some(template));

        let package = load_dir(&root).unwrap();
        assert_eq!(package.manifest.name, name);
        assert_eq!(lint(&package), [], "{tag}");
        let expected = [
            "types/luau/my-first.d.luau",
            ".luaurc",
            "tests/server_spec.lua",
        ];
        for file in expected {
            let text = fs::read_to_string(root.join(file)).unwrap();
            assert!(!text.contains("$NAME"), "{tag}: {file}");
        }
        let page = root.join("types/ui/my-first.d.ts");
        assert_eq!(page.exists(), template == Template::Ui);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_folder_with_something_in_it_is_left_alone() {
    let root = folder("taken");
    fs::create_dir_all(&root).unwrap();
    let name = ResourceName::parse("phone").unwrap();
    fs::write(root.join("mine.txt"), "mine").unwrap();
    let error = scaffold(&root, &name, Template::Basic).unwrap_err();
    assert!(error.to_string().contains("not an empty folder"), "{error}");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(&root).unwrap();

    // `my_panel` cannot be the host of a page.
    let name = ResourceName::parse("my_panel").unwrap();
    assert!(scaffold(&root, &name, Template::Ui).is_err());
    assert!(!root.exists());
}

#[test]
fn the_types_are_those_of_the_manifest() {
    let manifest = r#"
        manifest_version = 1
        name = "phone"
        version = "1.0.0"
        ui_page = "ui/index.html"

        [[events]]
        name = "phone:call-end"
        direction = "client_to_server"
        fields = { to = "optional<player>", why = "enum(busy,done)", at = "i64" }

        [[commands]]
        name = "dial"
        args = { number = "u32" }

        [[exports]]
        name = "contacts"
        side = "server"
        params = { player = "player" }
        returns = "list<string:1..64>"

        [[ui_callbacks]]
        name = "close"
        direction = "page_to_script"
        returns = "bool"

        [[ui_callbacks]]
        name = "show"
        direction = "script_to_page"
        fields = { names = "list<string>" }
    "#;
    let root = folder("types");
    install_types(&root, &Manifest::parse(manifest).unwrap()).unwrap();
    let luau = fs::read_to_string(root.join("types/luau/phone.d.luau")).unwrap();
    for line in [
        "export type Event_call_end = { [\"at\"]: long, [\"to\"]: (PlayerId)?, \
         [\"why\"]: \"busy\" | \"done\" }",
        "export type Command_dial = { [\"number\"]: integer }",
        "export type Export_contacts = (PlayerId) -> { string }",
        "export type Callback_close = {}",
        "export type Message_show = { [\"names\"]: { string } }",
    ] {
        assert!(luau.lines().any(|it| it == line), "{line}\nin\n{luau}");
    }
    let page = fs::read_to_string(root.join("types/ui/phone.d.ts")).unwrap();
    for line in [
        "  payload: { \"names\": (string)[] };",
        "  \"close\": { request: Record<string, never>; response: boolean };",
    ] {
        assert!(page.lines().any(|it| it == line), "{line}\nin\n{page}");
    }
    fs::remove_dir_all(root).unwrap();
}
