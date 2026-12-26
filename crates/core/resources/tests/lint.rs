//! What the lint finds in the scripts of a package, and what it keeps quiet about.

use sixm_resources::{Level, ResourcePackage, lint, load_dir};

/// The findings for a package `phone` that has `declared` in its manifest and these scripts.
fn findings(tag: &str, declared: &str, client: &str, server: &str) -> Vec<String> {
    let root = std::env::temp_dir().join(format!("sixm-lint-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let manifest = format!(
        "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
         client_scripts = [\"client.lua\"]\nserver_scripts = [\"server.lua\"]\n{declared}"
    );
    for (file, text) in [
        ("resource.toml", manifest.as_str()),
        ("client.lua", client),
        ("server.lua", server),
        ("prices.json", "{}"),
    ] {
        std::fs::write(root.join(file), text).unwrap();
    }
    let package = load_dir(&root).unwrap();
    let found = lint(&package);
    std::fs::remove_dir_all(root).unwrap();
    found.iter().map(ToString::to_string).collect()
}

const EVENTS: &str = r#"
capabilities = ["net.trigger", "players.read"]
files = ["prices.json"]

[[events]]
name = "phone:send"
direction = "client_to_server"

[[events]]
name = "phone:sent"
direction = "server_to_client"

[[commands]]
name = "call"

[[exports]]
name = "count"
side = "server"
"#;

#[test]
fn a_package_that_agrees_with_its_manifest_is_clean() {
    let client = "RegisterNetEvent('phone:sent')\nTriggerServerEvent('phone:send', {})";
    let server = r#"
        RegisterNetEvent "phone:send"
        AddEventHandler('phone:send', function(player)
            print(`{GetPlayerName(player)} sent something`)
            TriggerClientEvent('phone:sent', player)
        end)
        AddEventHandler('chat:said', function() end)
        RegisterCommand('call', function() end)
        exports('count', function() return 0 end)
        local prices = LoadResourceFile('prices.json')
    "#;
    let none: [&str; 0] = [];
    assert_eq!(findings("clean", EVENTS, client, server), none);
}

#[test]
fn what_the_host_would_refuse_is_an_error() {
    let client =
        "TriggerServerEvent('phone:sent')\nRegisterNetEvent('phone:other')\nGetPlayerPed()";
    let server = "\nLoadResourceFile('server.lua')\nRegisterCommand('dial', f)\n\
                  exports('all', f)\nEntity(1).state.fuel = 5\nTriggerClientEvent('phone:sent')\n\
                  GetPlayers() print('phone:send')";
    assert_eq!(
        findings("refused", EVENTS, client, server),
        [
            "client.lua:1: error: `phone:sent` is declared server_to_client",
            "client.lua:2: error: the manifest declares no net event `phone:other`",
            "client.lua:3: error: `GetPlayerPed` needs the capability `game.read`, which the \
             manifest does not declare",
            "server.lua:2: error: `server.lua` is not in the `files` of the manifest",
            "server.lua:3: error: the manifest declares no command `dial`",
            "server.lua:4: error: the manifest declares no export `all`",
            "server.lua:5: error: `Entity` needs the capability `statebag.read` or \
             `statebag.write`, which the manifest does not declare",
        ]
    );
}

#[test]
fn what_nobody_uses_is_a_warning() {
    let declared = format!("{EVENTS}\n[limits]\nmemory_mb = 64\n");
    let found = findings("unused", &declared, "RegisterNetEvent('phone:sent')", "");
    assert_eq!(
        found,
        [
            "resource.toml: warning: no script names the event `phone:send`",
            "resource.toml: warning: no script uses the capability `net.trigger`",
            "resource.toml: warning: no script uses the capability `players.read`",
            "resource.toml: warning: [limits] memory_mb is above the default: a server needs \
             `[resources] max_memory_mb` in server.toml for it",
        ]
    );
}

#[test]
fn names_that_are_not_those_of_the_host_are_left_alone() {
    let client = "local a, Stop = 1, function() end\nStop()\nengine.Start()\nengine:Restart()\n\
                  local t = { Ensure = 1 }\n-- SetConvar('a', 'b')\nlocal text = 'KickPlayer()'\n\
                  TriggerServerEvent('phone:' .. text)\nlocal b\nGetPlayers()";
    let server = "function SetEntityHealth() end";
    let declared = "capabilities = [\"net.trigger\", \"players.read\"]";
    let none: [&str; 0] = [];
    assert_eq!(findings("own", declared, client, server), none);
}

#[test]
fn a_page_needs_its_capability_without_a_script() {
    let declared = "files = [\"prices.json\"]\nui_page = \"prices.json\"";
    let none: [&str; 0] = [];
    assert_eq!(findings("page", declared, "", ""), none);
}

#[test]
fn a_file_that_is_no_text_is_an_error() {
    let manifest = "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
                    server_scripts = [\"server.lua\"]\n";
    let root = std::env::temp_dir().join(format!("sixm-lint-bytes-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("resource.toml"), manifest).unwrap();
    std::fs::write(root.join("server.lua"), [0xff, 0xfe]).unwrap();
    let package: ResourcePackage = load_dir(&root).unwrap();
    std::fs::remove_dir_all(root).unwrap();

    let [finding] = lint(&package).try_into().expect("one finding");
    assert_eq!((finding.level, finding.line), (Level::Error, None));
    assert_eq!(finding.file, "server.lua");
}
