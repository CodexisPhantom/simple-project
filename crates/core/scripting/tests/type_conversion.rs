//! One test per row of the table in scripting.md §2.4: what a script value becomes in the host, and
//! back. The host here says what it got, or gives it back.

mod common;

use std::sync::{Arc, Mutex};

use common::roomy;
use sixm_resources::ResourceName;
use sixm_scripting::api::*;
use sixm_scripting::{Error, LuaHost, Script};
use sixm_security::{Capability, CapabilitySet, Grant};
use sixm_telemetry::SystemClock;

/// Notes what it is called with.
#[derive(Default)]
struct Echo(Mutex<Vec<String>>);

impl Echo {
    fn note(&self, what: String) -> HostResult<()> {
        self.0.lock().expect("notes").push(what);
        Ok(())
    }
}

impl Commands for Echo {
    fn execute(&self, _: &Caller, source: Option<PlayerId>, line: &str) -> HostResult<()> {
        self.note(format!("{source:?} {line}"))
    }
    fn suggest(&self, _: &Caller, name: &str, values: &[String]) -> HostResult<()> {
        self.note(format!("{name} {values:?}"))
    }
}
impl Convars for Echo {
    fn get_int(&self, _: &Caller, _: &str, default: i64) -> HostResult<i64> {
        Ok(default)
    }
}
impl Entities for Echo {
    fn coords(&self, _: &Caller, _: EntityId) -> HostResult<Vector3> {
        let (x, y, z) = (1.5, -2.0, 0.25);
        Ok(Vector3 { x, y, z })
    }
    fn get_spawn_status(&self, _: &Caller, ticket: SpawnTicket) -> HostResult<SpawnStatus> {
        Ok(match ticket.0 {
            0 => SpawnStatus::Pending,
            1 => SpawnStatus::Ready(7),
            _ => SpawnStatus::Failed("no model".to_owned()),
        })
    }
    fn heading(&self, _: &Caller, _: EntityId) -> HostResult<f32> {
        Ok(0.1)
    }
    fn invoke_native(&self, _: &Caller, native: u64, cells: &[i64]) -> HostResult<Vec<i64>> {
        self.note(format!("{native:#x}"))?;
        Ok(cells.to_vec())
    }
    fn player_vehicle(&self, _: &Caller) -> HostResult<Option<EntityId>> {
        Ok(None)
    }
    fn put_in_vehicle(&self, _: &Caller, _: EntityId, _: EntityId, seat: u8) -> HostResult<()> {
        self.note(format!("seat {seat}"))
    }
    fn set_coords(&self, _: &Caller, _: EntityId, at: Vector3) -> HostResult<()> {
        self.note(format!("{at:?}"))
    }
    fn set_heading(&self, _: &Caller, _: EntityId, degrees: f32) -> HostResult<()> {
        self.note(format!("{degrees:?}"))
    }
}
impl Events for Echo {
    fn add_handler(&self, _: &Caller, _: &str, handler: HandlerId) -> HostResult<HandlerId> {
        Ok(handler)
    }
    fn remove_handler(&self, _: &Caller, handler: HandlerId) -> HostResult<()> {
        self.note(format!("removed {}", handler.0))
    }
    fn trigger_client_event(
        &self,
        _: &Caller,
        _: &str,
        _: Option<PlayerId>,
        payload: Payload,
    ) -> HostResult<Receipt> {
        self.note(format!("{:?}", payload.fields))?;
        let (accepted, refused) = (2, 1);
        Ok(Receipt { accepted, refused })
    }
}
impl Exports for Echo {
    fn call(&self, _: &Caller, _: &str, _: &str, args: Payload) -> HostResult<Payload> {
        Ok(args)
    }
}
impl Kvp for Echo {}
impl Players for Echo {
    fn ban(&self, _: &Caller, _: PlayerId, how: BanDuration, _: &str) -> HostResult<()> {
        self.note(format!("{how:?}"))
    }
    fn is_player_ace_allowed(&self, _: &Caller, _: PlayerId, ace: &str) -> HostResult<bool> {
        Ok(ace == "admin")
    }
    fn kick(&self, _: &Caller, player: PlayerId, reason: &str) -> HostResult<()> {
        self.note(format!("{player:?} {reason}"))
    }
    fn name(&self, _: &Caller, player: PlayerId) -> HostResult<String> {
        let message = format!("no player {}", player.0);
        Err(HostError::new(ErrorKind::NotFound, message))
    }
}
impl Resources for Echo {
    fn get_all(&self, _: &Caller) -> HostResult<Vec<(String, ResourceState)>> {
        let named = |name: &str, state| (name.to_owned(), state);
        Ok(vec![
            named("chat", ResourceState::Started),
            named("races", ResourceState::Failed),
        ])
    }
    fn load_file(&self, _: &Caller, _: &str) -> HostResult<Bytes> {
        Ok(Bytes(vec![0xff, 0, 0x41]))
    }
}
impl ServerEntities for Echo {
    fn create(&self, _: &Caller, request: SpawnRequest) -> HostResult<EntityId> {
        self.note(format!("{request:?}"))?;
        Ok(EntityId(9))
    }
}
impl StateBags for Echo {
    fn get(&self, _: &Caller, _: BagKey, key: &str) -> HostResult<Option<Scalar>> {
        Ok(match key {
            "entity" => Some(Scalar::Entity(EntityId(5))),
            "player" => Some(Scalar::Player(PlayerId(6))),
            "entities" => Some(Scalar::Entities(vec![EntityId(5), EntityId(6)])),
            _ => None,
        })
    }
    fn set(
        &self,
        _: &Caller,
        bag: BagKey,
        key: &str,
        value: Option<Scalar>,
        replicated: bool,
    ) -> HostResult<()> {
        self.note(format!("{bag:?} {key} {value:?} {replicated}"))
    }
}

/// Runs a script that asserts what it gets, and returns what the host got.
fn run(source: &str) -> Vec<String> {
    let echo = Arc::new(Echo::default());
    let mut host = LuaHost::server(roomy(), Arc::new(SystemClock), echo.clone());
    let everything = Capability::ALL.map(Grant::Capability);
    let everything = CapabilitySet::from_iter(everything);
    let name = ResourceName::parse("races").expect("name");
    let script = Script {
        file: "server/main.lua",
        source,
    };
    match host.start(&name, everything, &[script]) {
        Ok(_) => {}
        Err(Error::Script(error)) => panic!("{source}: {error}\n{}", error.trace),
        Err(error) => panic!("{source}: {error}"),
    }
    std::mem::take(&mut *echo.0.lock().expect("notes"))
}

/// Every call fails in the host's hands, with exactly this message, and never reaches the API.
fn refuses(calls: &[(&str, &str)]) {
    for (call, message) in calls {
        let source = format!(
            "local is_done, why = pcall(function() {call} end)
             assert(not is_done, 'it passed')
             local message = string.match(why, '^races/server/main.lua:1: invalid%-argument: (.*)$')
             assert(message == [=[{message}]=], why)"
        );
        assert_eq!(run(&source), Vec::<String>::new(), "{call}");
    }
}

#[test]
fn small_integers_are_checked_and_never_wrap() {
    assert_eq!(run("SetPedIntoVehicle(1, 2, 255)"), ["seat 255"]);
    let range = "seat: expected a whole number from 0 to 255, got";
    refuses(&[
        ("SetPedIntoVehicle(1, 2, 256)", &format!("{range} 256")),
        ("SetPedIntoVehicle(1, 2, -1)", &format!("{range} -1")),
        ("SetPedIntoVehicle(1, 2, 1.5)", &format!("{range} 1.5")),
        ("SetPedIntoVehicle(1, 2, '1')", &format!("{range} string")),
        ("SetPedIntoVehicle(1, 2, 0/0)", &format!("{range} NaN")),
        ("SetPedIntoVehicle(1, 2)", &format!("{range} nil")),
        (
            "GetPlayerName(2^32)",
            "player: expected a whole number from 0 to 4294967295, got 4294967296",
        ),
    ]);
}

#[test]
fn long_integers_are_numbers_up_to_2_53_and_text_beyond() {
    let notes = run(r#"
        local cells = InvokeNative("0x06843da7060a026b", {
            0, -1, 2^53, -2^53, "0x0020000000000001", "0xffffffffffffffff", "0x8000000000000000",
        })
        assert(cells[1] == 0 and cells[2] == -1 and cells[3] == 2^53 and cells[4] == -2^53)
        assert(cells[5] == "0x0020000000000001", cells[5])
        assert(cells[6] == -1 and cells[7] == "0x8000000000000000")
        InvokeNative(12, {})
        assert(GetConvarInt("limit", cells[5]) == cells[5])
    "#);
    assert_eq!(notes, ["0x6843da7060a026b", "0xc"]);
    let native = "native: expected a whole number from 0 up to 2^53, or its bits as \"0x…\", got";
    refuses(&[
        ("InvokeNative(-1, {})", &format!("{native} -1")),
        (
            "InvokeNative(2^54, {})",
            &format!("{native} 18014398509481984"),
        ),
        ("InvokeNative('0x+1', {})", &format!("{native} string")),
        ("InvokeNative('0x', {})", &format!("{native} string")),
        ("InvokeNative('12', {})", &format!("{native} string")),
    ]);
}

#[test]
fn floats_narrow_and_may_be_anything() {
    let notes = run("
        SetEntityHeading(1, 0.1)
        SetEntityHeading(1, 90)
        SetEntityHeading(1, 0/0)
        SetEntityHeading(1, 1e300)
        assert(math.abs(GetEntityHeading(1) - 0.1) < 1e-7)
    ");
    assert_eq!(notes, ["0.1", "90.0", "NaN", "inf"]);
    refuses(&[(
        "SetEntityHeading(1, '90')",
        "degrees: expected a number, got string",
    )]);
}

#[test]
fn booleans_are_only_booleans() {
    let notes = run("
        assert(IsPlayerAceAllowed(1, 'admin') == true)
        assert(IsPlayerAceAllowed(1, 'other') == false)
        Entity.state.set({ kind = 'global' }, 'key', nil, true)
    ");
    assert_eq!(notes, ["Global key None true"]);
    refuses(&[(
        "Entity.state.set({ kind = 'global' }, 'key', nil, 1)",
        "replicated: expected a boolean, got 1",
    )]);
}

#[test]
fn strings_are_utf_8() {
    assert_eq!(run("KickPlayer(1, 'à bientôt')"), ["PlayerId(1) à bientôt"]);
    refuses(&[
        ("KickPlayer(1, '\\xff')", "reason: the string is not UTF-8"),
        ("KickPlayer(1, 12)", "reason: expected a string, got 12"),
    ]);
}

#[test]
fn a_file_is_one_string_whatever_is_in_it() {
    run("assert(LoadResourceFile('map.bin') == '\\xff\\0A')");
}

#[test]
fn lists_have_no_holes_and_no_names() {
    let notes = run("
        AddCommandSuggestion('dial', { 'a', 'b' })
        AddCommandSuggestion('dial', {})
        -- What a metatable says about a table is not what is in it.
        local claims = { __len = function() error('ran') end, __index = function() error('ran') end }
        AddCommandSuggestion('dial', setmetatable({ 'c' }, claims))
    ");
    assert_eq!(notes, ["dial [\"a\", \"b\"]", "dial []", "dial [\"c\"]"]);
    let other = "values: expected a list from 1 up, got a table with other keys or a hole";
    refuses(&[
        ("AddCommandSuggestion('dial', { 'a', [3] = 'c' })", other),
        ("AddCommandSuggestion('dial', { 'a', name = 'c' })", other),
        ("AddCommandSuggestion('dial', { [0] = 'a' })", other),
        (
            "AddCommandSuggestion('dial', { 'a', nil, 'c' })",
            "values[2]: the list has a hole",
        ),
        (
            "AddCommandSuggestion('dial', { 'a', 2 })",
            "values[2]: expected a string, got 2",
        ),
        (
            "AddCommandSuggestion('dial', table.create(2049, 'a'))",
            "values: a list has at most 2048 elements, got 2049",
        ),
        (
            "AddCommandSuggestion('dial', 'a')",
            "values: expected a list, got string",
        ),
    ]);
}

#[test]
fn named_values_are_a_table_with_names() {
    run("
        local states = ListResources()
        assert(states.chat == 'started' and states.races == 'failed' and #states == 0)
    ");
}

#[test]
fn nil_is_none() {
    let notes = run("
        ExecuteCommand(nil, 'status')
        ExecuteCommand(3, 'status')
        assert(GetPlayerVehicle() == nil)
        assert(select('#', GetPlayerVehicle()) == 1)
    ");
    assert_eq!(notes, ["None status", "Some(PlayerId(3)) status"]);
}

#[test]
fn an_error_is_text_with_its_kind_and_the_line_that_called() {
    run("
        local is_done, why = pcall(function() return GetPlayerName(4) end)
        assert(not is_done and type(why) == 'string')
        assert(why == 'races/server/main.lua:2: not-found: no player 4', why)
        -- Nothing serves this one here.
        is_done, why = pcall(function() GetPlayerPing(4) end)
        assert(string.find(why, 'not-found: this host does not serve `players.ping`', 1, true), why)
        -- A coroutine survives a caught error and keeps its trace.
        local thread = coroutine.create(function()
            pcall(GetPlayerName, 4)
            coroutine.yield(debug.traceback())
            GetPlayerName(5)
        end)
        local _, trace = coroutine.resume(thread)
        assert(string.find(trace, 'races/server/main.lua:11', 1, true), trace)
        is_done, why = coroutine.resume(thread)
        assert(why == 'races/server/main.lua:12: not-found: no player 5', why)
    ");
}

#[test]
fn a_record_is_a_table_with_its_fields() {
    let notes = run("
        assert(CreatePed({ kind = 'ped', model = 7, at = vector.create(1, 2, 3), heading = 0 }) == 9)
        local receipt = TriggerClientEvent('races:start', nil)
        assert(receipt.accepted == 2 and receipt.refused == 1)
    ");
    let request = "SpawnRequest { kind: Ped, model: 7, at: Vector3 { x: 1.0, y: 2.0, z: 3.0 }, \
                   heading: 0.0 }";
    assert_eq!(notes, [request, "[]"]);
    refuses(&[
        (
            "CreatePed({ kind = 'ped', model = 7, at = { x = 1, y = 2 }, heading = 0 })",
            "request.at.z: expected a number, got nil",
        ),
        ("CreatePed('ped')", "request: expected a table, got string"),
    ]);
}

#[test]
fn an_enum_is_one_of_its_words() {
    assert_eq!(run("BanPlayer(1, 'permanent', '')"), ["Permanent"]);
    let words = "duration: expected \"hour\" or \"day\" or \"week\" or \"month\" or \"permanent\"";
    refuses(&[
        ("BanPlayer(1, 'Day', '')", &format!("{words}, got \"Day\"")),
        ("BanPlayer(1, 3600, '')", &format!("{words}, got number")),
    ]);
}

#[test]
fn a_variant_says_its_kind() {
    let notes = run("
        assert(GetSpawnStatus(0).kind == 'pending')
        local ready, failed = GetSpawnStatus(1), GetSpawnStatus(2)
        assert(ready.kind == 'ready' and ready.ready == 7)
        assert(failed.kind == 'failed' and failed.failed == 'no model')
        Entity.state.set({ kind = 'entity', entity = 4 }, 'key', 1, false)
        Entity.state.set({ kind = 'player', player = 5 }, 'key', 1, false)
    ");
    let expected = [
        "Entity(EntityId(4)) key Some(Int(1)) false",
        "Player(PlayerId(5)) key Some(Int(1)) false",
    ];
    assert_eq!(notes, expected);
    refuses(&[
        (
            "Entity.state.keys({ kind = 'world' })",
            "bag.kind: expected \"entity\" or \"player\" or \"global\", got \"world\"",
        ),
        (
            "Entity.state.keys({ kind = 'player' })",
            "bag.player: expected a whole number from 0 to 4294967295, got nil",
        ),
    ]);
}

#[test]
fn a_position_is_a_vector() {
    let notes = run("
        assert(GetEntityCoords(1) == vector.create(1.5, -2, 0.25))
        SetEntityCoords(1, vector.create(1, 2, 3))
        SetEntityCoords(1, { x = 1, y = 2, z = 3 })
    ");
    let at = "Vector3 { x: 1.0, y: 2.0, z: 3.0 }";
    assert_eq!(notes, [at, at]);
}

#[test]
fn a_payload_is_a_flat_table_of_plain_values() {
    let notes = run("
        TriggerClientEvent('races:start', 1, {
            b = true, f = 0.5, i = 3, s = 'x', at = vector.create(1, 2, 3),
            ints = { 1, 2 }, texts = { 'a' }, ['target.id'] = 4,
        })
        local back = CallExport('chat', 'echo', { count = 2, names = { 'a', 'b' } })
        assert(back.count == 2 and back.names[2] == 'b')
        local world = { kind = 'global' }
        assert(Entity.state.get(world, 'entity') == 5 and Entity.state.get(world, 'player') == 6)
        assert(Entity.state.get(world, 'entities')[2] == 6)
        assert(Entity.state.get(world, 'nothing') == nil)
    ");
    let fields = "[(\"at\", Position(Vector3 { x: 1.0, y: 2.0, z: 3.0 })), (\"b\", Boolean(true)), \
                  (\"f\", Float(0.5)), (\"i\", Int(3)), (\"ints\", Ints([1, 2])), \
                  (\"s\", Text(\"x\")), (\"target.id\", Int(4)), (\"texts\", Texts([\"a\"]))]";
    assert_eq!(notes, [fields]);
    let nested = "payload.target: a table in a payload is a list; for a field of it write a name \
                  with a dot, as in { [\"target.id\"] = 1 }";
    refuses(&[
        (
            "TriggerClientEvent('e', 1, { target = { id = 1 } })",
            nested,
        ),
        (
            "TriggerClientEvent('e', 1, { 1, 2 })",
            "payload: the fields of a payload have names, as in { count = 1 }",
        ),
        (
            "TriggerClientEvent('e', 1, { f = print })",
            "payload.f: expected a boolean, number, string, vector or list, got function",
        ),
        (
            "TriggerClientEvent('e', 1, { l = { 'a', 1 } })",
            "payload.l[2]: expected a string, got 1",
        ),
        (
            "TriggerClientEvent('e', 1, { s = string.rep('a', 1025) })",
            "payload.s: the string is longer than 1024 bytes",
        ),
        (
            "TriggerClientEvent('e', 1, { l = table.create(65, 1) })",
            "payload.l: a list in a payload has at most 64 elements",
        ),
        (
            "local p = {} for i = 1, 33 do p['f' .. i] = i end TriggerClientEvent('e', 1, p)",
            "payload: a payload has at most 32 fields",
        ),
    ]);
}

#[test]
fn a_handler_is_a_function_or_its_number() {
    let notes = run("
        local first = AddEventHandler('races:start', function() end)
        local second = AddEventHandler('races:start', function() end)
        assert(first ~= second)
        RemoveEventHandler(first)
    ");
    assert_eq!(notes, ["removed 1"]);
    refuses(&[
        ("RemoveEventHandler(7)", "handler: there is no handler 7"),
        (
            "AddEventHandler('races:start', 'name')",
            "handler: expected a function, got string",
        ),
    ]);
}

#[test]
fn an_argument_too_many_is_an_error() {
    // FiveM would send both numbers. Here the second one would be lost.
    run("
        local is_done, why = pcall(function() TriggerServerEvent('races:start', { a = 1 }, 2) end)
        assert(not is_done)
        local expected = 'invalid-argument: takes at most 2 arguments, got number as number 3'
        assert(string.find(why, expected, 1, true), why)
        KickPlayer(1, 'x', nil)
    ");
}
