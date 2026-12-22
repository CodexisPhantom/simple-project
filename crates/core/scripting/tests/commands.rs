//! Lines of the console and the chat, and who may run them (scripting.md §10.3).

mod common;

use std::sync::Arc;

use common::{Lines, declaring, roomy};
use sixm_scripting::api::*;
use sixm_scripting::{Error, LuaHost, Script};
use sixm_security::ResourceId;
use sixm_security::capability::{CapabilitySet, Grant};
use sixm_telemetry::VirtualClock;

/// Player 1 is an admin.
struct World;
impl Players for World {
    fn is_player_ace_allowed(&self, _: &Caller, player: PlayerId, ace: &str) -> HostResult<bool> {
        Ok(player.0 == 1 && ace == "command.kick")
    }
}
impl Convars for World {}
impl Entities for World {}
impl Events for World {}
impl Kvp for World {}
impl Resources for World {}
impl ServerEntities for World {}
impl StateBags for World {}

const DECLARED: &str = r#"
    [[commands]]
    name = "phone"
    args = { sub = "enum(dial,hangup)", number = "optional<u32:1..999>" }

    [[commands]]
    name = "say"
    args = { to = "player", loud = "bool", text = "string:1..40" }

    [[commands]]
    name = "mark"
    args = { at = "vector3", scale = "f32", of = "list<u8>" }

    [[commands]]
    name = "kick"
    args = { who = "player" }
    restricted = true
"#;

const HANDLERS: &str = r#"
    local function show(source, args, line)
        local fields = {}
        for name, value in args do
            table.insert(fields, name .. "=" .. if type(value) == "table"
                then table.concat(value, ",") else tostring(value))
        end
        table.sort(fields)
        print(source, table.concat(fields, " "), "[" .. line .. "]")
    end
    for _, name in { "phone", "say", "mark", "kick" } do RegisterCommand(name, show) end
"#;

struct Server {
    host: LuaHost,
    clock: Arc<VirtualClock>,
    lines: Lines,
}

fn kicks() -> CapabilitySet {
    CapabilitySet::from_iter([Grant::Command("kick".to_owned())])
}

impl Server {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let host = LuaHost::server(roomy(), clock.clone(), Arc::new(World));
        let lines = Lines::default();
        Self { host, clock, lines }
    }

    fn try_start(
        &mut self,
        name: &str,
        granted: CapabilitySet,
        source: &str,
    ) -> Result<ResourceId, Error> {
        let file = "server/main.lua";
        let manifest = declaring(name, DECLARED);
        self.host
            .start(&manifest, granted, &[Script { file, source }])
    }

    fn start(&mut self, name: &str, granted: CapabilitySet, source: &str) -> ResourceId {
        let started = self.try_start(name, granted, source);
        started.unwrap_or_else(|error| panic!("{error}"))
    }

    /// What the handler printed in the next tick.
    fn typed(&mut self, source: Option<u32>, line: &str) -> Result<String, String> {
        let ran = self.host.run_command(source.map(PlayerId), line);
        ran.map_err(|error| error.to_string())?;
        Ok(self.tick())
    }

    fn tick(&mut self) -> String {
        self.clock.advance(1000);
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || host.tick());
        let lines = self.lines.taken().into_iter();
        let lines = lines.map(|line| {
            let line = line.trim_start_matches("INFO ");
            line.split(" resource=").next().unwrap_or(line).to_owned()
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

#[test]
fn a_line_becomes_typed_arguments() {
    let mut server = Server::new();
    server.start("phone", kicks(), HANDLERS);
    for (line, shown) in [
        (
            "phone dial 112",
            "nil\tnumber=112 sub=dial\t[phone dial 112]",
        ),
        ("  phone   hangup ", "nil\tsub=hangup\t[phone   hangup]"),
        (
            "say 4 true  hello  \"you\" ",
            "nil\tloud=true text=hello  \"you\" to=4\t[say 4 true  hello  \"you\"]",
        ),
        (
            "say 4 false \"hi there\"",
            "nil\tloud=false text=hi there to=4\t[say 4 false \"hi there\"]",
        ),
        (
            "say 4 true \"a\" and \"b\"",
            "nil\tloud=true text=\"a\" and \"b\" to=4\t[say 4 true \"a\" and \"b\"]",
        ),
        (
            "mark 1 -2.5 3 0.5 7 8 9",
            "nil\tat=1, -2.5, 3 of=7,8,9 scale=0.5\t[mark 1 -2.5 3 0.5 7 8 9]",
        ),
    ] {
        assert_eq!(server.typed(None, line).as_deref(), Ok(shown), "{line}");
    }
    let shown = server.typed(Some(3), "phone hangup").expect("it ran");
    assert!(shown.starts_with("3\tsub=hangup"), "{shown}");
}

#[test]
fn a_line_that_does_not_fit_says_how_it_should_be() {
    let mut server = Server::new();
    server.start("phone", kicks(), HANDLERS);
    let usage = "; usage: phone <sub: dial|hangup> [number: u32]";
    for (line, why) in [
        (
            "phone call",
            format!("sub: not one of the declared literals{usage}"),
        ),
        ("phone", format!("sub: missing{usage}")),
        (
            "phone dial 0",
            format!("number: number out of range{usage}"),
        ),
        (
            "phone dial x",
            format!("number: expected a whole number, got `x`{usage}"),
        ),
        (
            "phone dial 1 2",
            format!("`2` is one argument too many{usage}"),
        ),
    ] {
        let refused = server.typed(None, line);
        assert_eq!(refused, Err(format!("invalid-argument: {why}")), "{line}");
    }
    for (line, why) in [
        ("say 4 yes hello", "loud: expected true or false, got `yes`"),
        ("say 4 true", "text: missing"),
        ("mark 1 2", "at: expected a number, got ``"),
        ("mark 1 2 3 0.5 1 \"2", "a quote is not closed"),
        ("mark 1 2 inf 1", "at: number out of range"),
        ("dial 1", "not-found: there is no command `dial`"),
        ("", "not-found: there is no command ``"),
    ] {
        let refused = server.typed(None, line).expect_err(line);
        assert!(refused.contains(why), "{line}: {refused}");
    }
    assert!(server.host.run_command(None, &"x".repeat(1025)).is_err());
    assert_eq!(server.tick(), "", "nothing ran");
}

#[test]
fn a_restricted_command_needs_the_grant_and_the_player() {
    let mut server = Server::new();
    let refused = server.try_start("phone", CapabilitySet::default(), HANDLERS);
    let refused = refused.expect_err("no grant").to_string();
    assert!(
        refused.contains("capability-denied: `command.kick`"),
        "{refused}"
    );
    assert!(server.host.commands().is_empty(), "nothing is left of it");

    server.start("phone", kicks(), HANDLERS);
    assert!(
        server
            .typed(None, "kick 4")
            .expect("the console may")
            .contains("who=4")
    );
    assert!(
        server
            .typed(Some(1), "kick 4")
            .expect("an admin may")
            .contains("who=4")
    );
    let refused = server.typed(Some(2), "kick 4");
    let why = "capability-denied: player 2 may not run `kick`";
    assert_eq!(refused, Err(why.to_owned()));
}

/// A resource without grants must not get around that through one that has them.
#[test]
fn a_script_runs_commands_with_its_own_grants() {
    let mut server = Server::new();
    server.start("admin", kicks(), HANDLERS);
    let calls = "ExecuteCommand(nil, 'phone hangup')
        for _, source in { 0, 1 } do
            local source = if source == 0 then nil else source
            local ok, error = pcall(ExecuteCommand, source, 'kick 4')
            assert(not ok and string.find(error, '`command.kick` is not granted', 1, true), error)
        end";
    server.start("phone", CapabilitySet::default(), calls);
    assert_eq!(server.tick(), "nil\tsub=hangup\t[phone hangup]");
    server.start("other", kicks(), "ExecuteCommand(nil, 'kick 4')");
    assert_eq!(server.tick(), "nil\twho=4\t[kick 4]");
}

#[test]
fn a_command_belongs_to_the_resource_that_registered_it_first() {
    let mut server = Server::new();
    let id = server.start(
        "phone",
        CapabilitySet::default(),
        "RegisterCommand('phone', function() print('old') end)
        RegisterCommand('phone', function() print('new') Wait(0) print('later') end)
        AddCommandSuggestion('phone', { 'dial 112' })
        local ok, error = pcall(RegisterCommand, 'fone', print)
        assert(not ok and string.find(error, 'no command `fone`; it has `phone`, `say`', 1, true))",
    );
    let other = "for call, why in {
            [function() RegisterCommand('phone', print) end] = 'another resource has',
            [function() AddCommandSuggestion('phone', {}) end] = 'registered no command `phone`',
        } do
            local ok, error = pcall(call)
            assert(not ok and string.find(error, why, 1, true), error)
        end";
    server.start("other", CapabilitySet::default(), other);
    let commands = server.host.commands();
    let [command] = &commands[..] else {
        panic!("{commands:?}");
    };
    assert_eq!(
        (&*command.name, command.resource.as_str()),
        ("phone", "phone")
    );
    assert_eq!(command.usage, "phone <sub: dial|hangup> [number: u32]");
    assert_eq!(command.suggestions, ["dial 112"]);
    assert!(!command.is_restricted);

    assert_eq!(server.typed(None, "phone hangup").as_deref(), Ok("new"));
    assert_eq!(server.tick(), "later");
    assert!(server.host.stop(id));
    assert!(server.host.commands().is_empty());
    assert!(server.typed(None, "phone hangup").is_err());
}
