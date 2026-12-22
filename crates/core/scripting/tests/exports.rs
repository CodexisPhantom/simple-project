//! One resource calls a function of another (scripting.md §10.2).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Looks, declaring, manifest, roomy};
use sixm_resources::{Backend, ResourceName};
use sixm_scripting::api::*;
use sixm_scripting::{Error, ErrorKind, LuaHost, Script, ScriptError};
use sixm_security::{CapabilitySet, ResourceId};
use sixm_telemetry::SystemClock;

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}
impl StateBags for World {}

const CONTACTS: &str = r#"
    [[exports]]
    name = "count"
    side = "server"
    params = { player = "player", kind = "optional<enum(friend,work)>", most = "optional<u8:1..9>" }
    returns = "u32:0..100"

    [[exports]]
    name = "names"
    side = "server"
    params = { of = "list<entity>", scale = "f32" }
    returns = "optional<list<string>>"

    [[exports]]
    name = "forget"
    side = "server"

    [[exports]]
    name = "late"
    side = "server"

    [[exports]]
    name = "page"
    side = "client"
"#;

/// A host that knows of one resource that does not run.
fn host() -> LuaHost {
    let mut host = LuaHost::server(roomy(), Arc::new(SystemClock), Arc::new(World));
    let bank = ResourceName::parse("bank").expect("a name");
    host.note(&bank, &sixm_resources::ResourceState::Stopped);
    host
}

fn start(
    host: &mut LuaHost,
    name: &str,
    declared: &str,
    source: &str,
) -> Result<ResourceId, Error> {
    let file = "server/main.lua";
    let manifest = declaring(name, declared);
    host.start(
        &manifest,
        CapabilitySet::default(),
        &[Script { file, source }],
    )
}

/// Starts `contacts` with `handlers`, then runs `calls` in `phone`, which asserts.
fn phone(handlers: &str, calls: &str) -> (LuaHost, Result<ResourceId, Error>) {
    let mut host = host();
    let started = start(&mut host, "contacts", CONTACTS, handlers);
    started.unwrap_or_else(|error| panic!("{error}"));
    let source = format!(
        "local function fails(why, fn, ...)
            local ok, error = pcall(fn, ...)
            assert(not ok and string.find(error, why, 1, true), error)
        end
        {calls}"
    );
    let phone = start(&mut host, "phone", "", &source);
    (host, phone)
}

fn passes(handlers: &str, calls: &str) -> Vec<ScriptError> {
    let (mut host, phone) = phone(handlers, calls);
    if let Err(error) = phone {
        panic!("{error}");
    }
    host.take_errors()
}

#[test]
fn a_call_answers_with_a_typed_value() {
    let errors = passes(
        "exports('count', function(player, kind, most)
            assert(player == 7, player)
            assert(kind == nil or kind == 'work', kind)
            return (most or 1) * 10
        end)
        exports('names', function(of, scale)
            assert(#of == 2 and of[2] == 9 and scale == 3)
            return { 'ann', 'bo' }
        end)
        exports('forget', function(...) assert(select('#', ...) == 0) end)",
        "assert(exports.contacts:count(7) == 10)
        assert(exports['contacts']:count(7, 'work', 9) == 90)
        assert(exports.contacts:count(7, nil, 2) == 20, 'a hole is an optional one')
        assert(exports.contacts:names({ 5, 9 }, 3)[2] == 'bo')
        assert(exports.contacts:forget() == nil)
        assert(CallExport('contacts', 'count', { most = 3, player = 7 }).result == 30)",
    );
    assert_eq!(errors, []);
}

#[test]
fn arguments_that_do_not_fit_are_an_error_where_the_call_is() {
    let handlers = "exports('count', function() error('it ran') end)";
    let error = phone(handlers, "\nexports.contacts:count('ann')").1;
    let Err(Error::Script(error)) = error else {
        panic!("{error:?}");
    };
    assert_eq!((&*error.file, error.line), ("server/main.lua", 6));
    let message = "invalid-argument: player: expected player, got a string";
    assert_eq!(error.message, message);

    let errors = passes(
        handlers,
        "local contacts = exports.contacts
        fails('player: missing', contacts.count, contacts)
        fails('at most 3 arguments', contacts.count, contacts, 7, 'work', 1, 2)
        fails('kind: not one of the declared literals', contacts.count, contacts, 7, 'foe')
        fails('most: number out of range', contacts.count, contacts, 7, nil, 10)
        fails('player: expected player, got a whole number', contacts.count, contacts, -1)
        fails('age: not declared', CallExport, 'contacts', 'count', { player = 7, age = 3 })
        fails('call it with a colon', contacts.count, 7)",
    );
    assert_eq!(errors, []);
}

/// A table as large as the memory allows costs as much as one that is a bit too large.
#[test]
fn a_table_that_is_too_large_is_not_read_to_its_end() {
    let (host, phone) = phone(
        "exports('count', function() end)",
        "large = table.create(1000000, 1)
        nested = { { {} } }
        function try(what)
            fails('invalid-argument', exports.contacts.count, exports.contacts, what)
        end",
    );
    let vm = host.vm(phone.expect("phone")).expect("it runs");
    let lua = vm.lua();
    let calls = lua.load("for _ = 1, 100 do try(large) try(nested) end");
    let calls = calls.into_function().expect("chunk");
    let started = Instant::now();
    calls.call::<()>(()).expect("each is refused");
    // To read it would be 10 ms, a hundred times.
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn what_is_not_there_says_what_is() {
    let errors = passes(
        "exports('count', function() return 1 end)
        local ok, error = pcall(exports, 'cuont', print)
        assert(not ok and string.find(error, 'declares no export `cuont`', 1, true), error)
        assert(string.find(error, 'it has `count`, `names`, `forget`, `late`', 1, true), error)",
        "local contacts = exports.contacts
        fails('not-found: `contacts` declares no export `page`', contacts.page, contacts)
        fails('it has `count`, `names`', contacts.page, contacts)
        fails('declares `late` and did not register it', contacts.late, contacts)
        fails('not-started: `bank` is stopped', exports.bank.pay, exports.bank)
        fails('not-started: `shop` is not on this server', exports.shop.buy, exports.shop)",
    );
    assert_eq!(errors, []);
}

#[test]
fn a_resource_that_stopped_answers_no_more() {
    let (mut host, phone) = phone(
        "exports('forget', function() end)",
        "exports.contacts:forget()
        CreateThread(function() exports.contacts:forget() end)",
    );
    phone.expect("phone");
    assert!(host.stop(ResourceId(1)));
    std::thread::sleep(Duration::from_millis(1));
    host.tick();
    let errors = host.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.starts_with("not-started: `contacts`"));
}

#[test]
fn an_answer_has_the_declared_type() {
    let errors = passes(
        "exports('count', function(player) if player > 1 then return player * 100 end end)
        exports('forget', function() return 1 end)",
        "local contacts = exports.contacts
        fails('what `count` of `contacts` answered: result: missing', contacts.count, contacts, 1)
        fails('answered: result: number out of range', contacts.count, contacts, 2)
        fails('answered: result: not declared', contacts.forget, contacts)",
    );
    assert_eq!(errors, []);
}

#[test]
fn an_error_reaches_who_called_with_its_line_and_is_reported_too() {
    let errors = passes(
        "exports('count', function()
            error('no such player')
        end)",
        "local contacts = exports.contacts
        fails('export-failed: contacts/server/main.lua:2: no such player', contacts.count, contacts, 1)",
    );
    let [error] = &errors[..] else {
        panic!("{errors:?}");
    };
    assert_eq!(error.resource.as_str(), "contacts");
    assert_eq!(error.message, "no such player");
}

#[test]
fn an_export_may_not_wait() {
    let (mut host, phone) = phone(
        "exports('count', function() Wait(1) end)
        exports('forget', function() coroutine.yield() end)
        exports('late', function() CreateThread(function() Wait(0) end) end)",
        "CreateThread(function()
            local contacts = exports.contacts
            fails('export-yielded: Wait in an export', contacts.count, contacts, 1)
            fails('export-yielded: `forget` of `contacts` yielded', contacts.forget, contacts)
            contacts:late()
            Wait(0)
            done = true
        end)",
    );
    let phone = phone.expect("phone");
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(1));
        host.tick();
    }
    let errors = host.take_errors();
    assert_eq!(errors.len(), 1, "of the one that waited: {errors:?}");
    let vm = host.vm(phone).expect("it runs");
    assert!(vm.lua().globals().get::<bool>("done").expect("a boolean"));
}

const DEEP: &str = r#"
    [[exports]]
    name = "deeper"
    side = "server"
    params = { depth = "u8" }
    returns = "u8"
"#;

/// Two resources that call each other until `depth` is 0.
fn each_other(host: &mut LuaHost) -> ResourceId {
    let handler = |other: &str| {
        format!(
            "exports('deeper', function(depth)
                if depth == 0 then return 0 end
                return exports.{other}:deeper(depth - 1) + 1
            end)"
        )
    };
    start(host, "one", DEEP, &handler("two")).expect("one");
    start(host, "two", DEEP, &handler("one")).expect("two")
}

#[test]
fn eight_calls_may_be_inside_each_other() {
    let mut host = host();
    each_other(&mut host);
    let calls = "assert(exports.one:deeper(7) == 7)
        local ok, error = pcall(exports.one.deeper, exports.one, 8)
        assert(not ok and string.find(error, '9 deep, and 8 is the most', 1, true), error)
        assert(exports.one:deeper(7) == 7, 'the depth is counted down again')";
    let started = start(&mut host, "phone", "", calls);
    started.unwrap_or_else(|error| panic!("{error}"));
}

#[test]
fn a_thousand_chains_leave_nothing_behind() {
    let mut host = host();
    let two = each_other(&mut host);
    let calls = "CreateThread(function()
        while true do
            for _ = 1, 100 do exports.one:deeper(7) end
            Wait(0)
        end
    end)";
    let phone = start(&mut host, "phone", "", calls).unwrap_or_else(|error| panic!("{error}"));
    let mut used = Vec::new();
    for _ in 0..10 {
        host.tick();
        assert!(host.take_errors().is_empty());
        used.push([two, phone].map(|id| {
            let vm = host.vm(id).expect("it runs");
            vm.lua().gc_collect().expect("collected");
            vm.used_memory()
        }));
    }
    // A table of 16 KiB comes and goes. If each of the 5,600 calls in between left 6 bytes, it would
    // be more than this.
    for (early, late) in used[2].iter().zip(used[9]) {
        assert!(late <= early + (32 << 10), "{used:?}");
    }
}

/// The time of the caller bounds the chain, however much each of the others still has.
#[test]
fn a_chain_has_the_time_of_the_one_that_started_it() {
    let mut config = roomy();
    config.cpu_deadline_server = Duration::from_millis(1);
    config.check_stride = 1;
    // 10 µs pass at each look.
    let mut host = LuaHost::server(config, Looks::new(10, 10), Arc::new(World));
    let wastes = "exports('deeper', function() for _ = 1, 60 do end return 0 end)";
    start(&mut host, "one", DEEP, wastes).expect("one");
    // Each call alone is well within a millisecond.
    start(&mut host, "single", "", "exports.one:deeper(0)").expect("one call");
    let many = "for _ = 1, 3 do pcall(exports.one.deeper, exports.one, 0) end while true do end";
    let error = start(&mut host, "phone", "", many).expect_err("too long");
    let Error::Script(error) = error else {
        panic!("{error}");
    };
    assert_eq!(error.kind, ErrorKind::Budget);
    assert_eq!(error.resource.as_str(), "phone");
    let vm = host.vm(ResourceId(1)).expect("it runs");
    assert!(!vm.is_hopeless(), "the caller is to blame");
}

/// Its callers lose a thread each time. They are not stopped for it.
#[test]
fn an_export_that_never_ends_costs_its_own_resource() {
    let mut config = roomy();
    config.cpu_deadline_server = Duration::from_millis(1);
    config.check_stride = 1;
    // Time passes only when it is looked at, so a busy machine cannot take it from the others.
    let mut host = LuaHost::server(config, Looks::new(10, 10), Arc::new(World));
    let endless = "exports('deeper', function() while true do end end)";
    let one = start(&mut host, "one", DEEP, endless).expect("one");
    // A third resource is between them.
    let passes = "exports('deeper', function() return exports.one:deeper(0) end)";
    let two = start(&mut host, "two", DEEP, passes).expect("two");
    let calls = "CreateThread(function()
        while true do
            CreateThread(function() exports.two:deeper(0) end)
            Wait(0)
        end
    end)";
    let phone = start(&mut host, "phone", "", calls).expect("phone");
    for _ in 0..7 {
        host.tick();
    }
    assert!(host.vm(one).is_none(), "it went over its time five times");
    assert!(host.vm(two).is_some() && host.vm(phone).is_some());
}

#[test]
fn a_declaration_no_payload_can_carry_is_an_error_at_the_start() {
    let declared = "[[exports]]\nname = \"all\"\nside = \"server\"\nreturns = \"list<bool>\"\n";
    let error = start(&mut host(), "phone", declared, "").expect_err("refused");
    let message = error.to_string();
    assert!(message.contains("export `all`"), "{message}");
    assert!(message.contains("cannot carry this `list`"), "{message}");
    assert_eq!(manifest("phone").exports.len(), 0);
}
