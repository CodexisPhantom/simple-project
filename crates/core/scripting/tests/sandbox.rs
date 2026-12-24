//! What a script finds, and what it is refused (scripting.md §4.2).

mod common;

use common::{roomy, run, vm};
use sixm_scripting::{Config, ErrorKind, Vm};

/// Runs `source`, which has to end in a refusal with `message` that is counted.
fn is_refused(vm: &Vm, source: &str, message: &str) {
    let before = vm.violations();
    let error = run(vm, 1, source).expect_err(source);
    assert_eq!(error.kind, ErrorKind::Sandbox, "{source}: {error}");
    assert!(error.message.contains(message), "{source}: {error}");
    let place = (&*error.file, error.line);
    assert_eq!(place, ("server/main.lua", 1), "{}", error.trace);
    assert_eq!(vm.violations(), before + 1, "{source}");
}

fn passes(vm: &Vm, source: &str) {
    passes_in(vm, 1, source);
}

fn passes_in(vm: &Vm, tick: u64, source: &str) {
    if let Err(error) = run(vm, tick, source) {
        panic!("{source}: {error}\n{}", error.trace);
    }
}

#[test]
fn only_the_listed_globals_are_there() {
    let vm = vm(&roomy());
    passes(
        &vm,
        r#"
        local function names(of)
            local found = {}
            for name in pairs(of) do found[#found + 1] = name end
            table.sort(found)
            return table.concat(found, " ")
        end
        local expected = {
            [_G] = "_G _VERSION assert bit32 buffer collectgarbage coroutine debug error "
                .. "getmetatable ipairs load loadstring math next os pairs pcall print rawequal "
                .. "rawget rawlen rawset select setmetatable string table tonumber tostring type "
                .. "typeof unpack utf8 vector xpcall",
            [coroutine] = "close create isyieldable resume running status wrap yield",
            [debug] = "getinfo info traceback",
            [os] = "clock date difftime time",
        }
        for library, list in pairs(expected) do
            assert(names(library) == list, names(library))
        end
        assert(math.pi and math.random and math.randomseed)
        -- The methods of a string are the guarded ones, too.
        assert(getmetatable("").__index == string)
        for _, gone in ipairs { "dofile", "loadfile", "require", "io", "package", "ffi",
            "getfenv", "setfenv", "newproxy", "gcinfo" } do
            assert(_G[gone] == nil, gone)
        end
        "#,
    );
    assert_eq!(vm.violations(), 0);
}

#[test]
fn load_takes_text_and_stays_in_the_resource() {
    let vm = vm(&roomy());
    for bytecode in [r#"load("\27Lua")"#, r#"loadstring("\6\3")"#] {
        is_refused(&vm, bytecode, "bytecode chunks are refused");
    }
    is_refused(&vm, "load(function() end)", "load takes a string only");
    is_refused(
        &vm,
        r#"load(("x"):rep(65537))"#,
        "a chunk of load is larger",
    );
    passes(
        &vm,
        r#"
        assert(string.dump == nil and load("") ~= nil)
        assert(load("answer = 42; return answer")() == 42 and answer == 42)
        -- The mode a script asks for does not count, and what Lua cannot read is no error.
        assert(load("return 1", "chunk", "b")() == 1)
        local nothing, why = load("return +", "@other/server/main.lua")
        assert(nothing == nil and why:find("^races/load"), why)
        assert(not pcall(load, "return 1", "chunk", "t", {}))
        -- A file sees what another one changed, also after it was read.
        Config = { Price = 10 }
        local price = load("return Config.Price")
        Config.Price = 20
        assert(price() == 20)
        function string.trim(text) return text:match("^%s*(.-)%s*$") end
        assert(load("return (' a '):trim()")() == "a")
        "#,
    );
}

#[test]
fn the_collector_cannot_be_stopped() {
    let vm = vm(&roomy());
    for option in ["collect", "stop", "restart", "setpause", "step"] {
        let source = format!("collectgarbage('{option}')");
        is_refused(&vm, &source, "collectgarbage only takes");
    }
    passes(&vm, "assert(collectgarbage('count') > 0)");
}

#[test]
fn one_call_cannot_take_all_the_memory_or_time() {
    let vm = vm(&roomy());
    for source in [
        r#"string.find("x", ("a"):rep(257), 1, true)"#,
        r#"("x"):find(("a"):rep(257))"#,
        r#"string.split("x", ("a"):rep(257))"#,
    ] {
        is_refused(&vm, source, "looks for more than 256 bytes");
    }
    passes(
        &vm,
        r#"
        -- What asks for too much gets an error and no memory. So Luau has it.
        for _, greedy in ipairs {
            function() return ("x"):rep(2 ^ 30) end,
            function() return ("x"):rep(1e9) end,
            function() return table.create(1e9, 1) end,
            function() return buffer.create(1e9) end,
            function() return string.format("%2000000d", 1) end,
        } do
            assert(not pcall(greedy))
        end
        -- These count what is there and not what somebody says is there.
        local liar = setmetatable({}, { __len = function() return 1e9 end })
        table.sort(liar, tonumber)
        table.move({}, 1, 1e9, 2)
        assert(table.concat(liar) == "")

        assert(("key=value"):match("(%w+)=(%w+)") == "key")
        assert(("a,b"):split(",")[2] == "b" and ("a.b"):find(".", 1, true) == 2)
        "#,
    );
    assert!(vm.used_memory() < 1 << 20, "nothing was made");
}

#[test]
fn coroutines_are_counted_and_nest_only_so_deep() {
    let vm = vm(&Config {
        max_threads_server: 64,
        ..roomy()
    });
    passes(
        &vm,
        r#"
        -- The script itself runs in one, too.
        alive = {}
        for index = 1, 63 do alive[index] = coroutine.create(function() end) end
        "#,
    );
    is_refused(&vm, "coroutine.create(print)", "too many coroutines");
    is_refused(&vm, "coroutine.wrap(print)", "too many coroutines");
    // The next tick: in this one nothing is looked at again.
    passes_in(
        &vm,
        2,
        r#"
        -- One that is closed and one that has ended make room.
        coroutine.close(alive[1])
        alive[1] = coroutine.create(function() end)
        coroutine.resume(alive[2])
        alive[2] = coroutine.create(function() end)
        alive[3] = nil
        "#,
    );
    // What nobody holds is found by a collection, and there is one in a tick.
    passes_in(
        &vm,
        3,
        r#"
        alive[3] = coroutine.wrap(function(...) return ... end)
        assert(alive[3](7) == 7)
        alive = nil
        for _ = 1, 1000 do coroutine.wrap(function() end)() end
        "#,
    );
    passes_in(
        &vm,
        4,
        r#"
        local function nest(depth)
            deepest = depth
            local ok, why = coroutine.resume(coroutine.create(function() nest(depth + 1) end))
            assert(ok, why)
        end
        assert(not pcall(nest, 1))
        "#,
    );
    let deepest: u32 = vm.lua().globals().get("deepest").expect("depth");
    assert_eq!(deepest, 64, "one in each coroutine");
}

/// A full collection takes milliseconds with a large state: a script that keeps asking does not get
/// one each time.
#[test]
fn at_the_limit_a_state_is_collected_once_in_a_tick() {
    let vm = vm(&Config {
        max_threads_server: 8,
        ..roomy()
    });
    passes(
        &vm,
        r#"
        alive = {}
        for index = 1, 7 do alive[index] = coroutine.create(print) end
        assert(not pcall(coroutine.create, print))
        seen = setmetatable({ {} }, { __mode = "v" })
        assert(not pcall(coroutine.create, print))
        assert(seen[1], "it collected again")
        alive[1] = nil
        assert(not pcall(coroutine.create, print), "before the next tick")
        "#,
    );
    passes_in(&vm, 2, "assert(coroutine.create(print))");
}

#[test]
fn coroutines_yield_through_the_guards() {
    passes(
        &vm(&roomy()),
        r#"
        local values = coroutine.wrap(function(a)
            local ok, b = pcall(function() return coroutine.yield(a + 1) end)
            local _, c = xpcall(function() return coroutine.yield(b + 1) end, tostring)
            error("the end " .. c)
        end)
        assert(values(1) == 2 and values(10) == 11)
        local ok, why = pcall(values, "x")
        assert(not ok and tostring(why):find("server/main.lua:5: the end x"), why)
        assert(not pcall(values))
        "#,
    );
}

/// Stands for a handle of the host, such as one to a state bag.
struct Handle;

impl mlua::UserData for Handle {}

#[test]
fn a_handle_of_the_host_keeps_its_metatable() {
    let vm = vm(&roomy());
    let handle = vm.lua().create_userdata(Handle).expect("handle");
    vm.lua().globals().set("bag", handle).expect("global");
    passes(
        &vm,
        r#"
        assert(not pcall(setmetatable, bag, {}))
        assert(type(getmetatable(bag)) ~= "table")
        "#,
    );
}

#[test]
fn there_are_no_finalizers() {
    let vm = vm(&roomy());
    passes(
        &vm,
        "setmetatable({}, { __gc = function() finalized = true end })",
    );
    vm.lua().gc_collect().expect("collection");
    passes(&vm, "assert(finalized == nil)");
}

#[test]
fn an_error_says_where() {
    let vm = vm(&roomy());
    let error = run(&vm, 1, "\nlocal nothing\nnothing.field = 1").expect_err("nil");
    assert_eq!(error.kind, ErrorKind::Runtime);
    assert!(
        error
            .to_string()
            .starts_with("races/server/main.lua:3: attempt to index nil"),
        "{error}"
    );
    assert!(
        error.trace.contains("server/main.lua:3  "),
        "{}",
        error.trace
    );

    let error = run(&vm, 1, "local = 1").expect_err("syntax");
    assert_eq!((error.kind, error.line), (ErrorKind::Runtime, 1));
    let error = run(&vm, 1, "coroutine.yield()").expect_err("yield");
    assert!(error.message.contains("outside a coroutine"), "{error}");
    // A refusal a script caught is not what ended it.
    let source = "pcall(load, print)\nerror('mine')";
    let error = run(&vm, 1, source).expect_err("error");
    assert_eq!((error.kind, &*error.message), (ErrorKind::Runtime, "mine"));
    assert_eq!(vm.violations(), 1);
}

#[test]
fn states_do_not_see_each_other_and_draw_other_numbers() {
    let (one, other) = (vm(&roomy()), vm(&roomy()));
    let draw = "shared = (shared or 0) + 1; drawn = math.random(1, 1e9)";
    let drawn = [&one, &other].map(|vm| {
        passes(vm, draw);
        let globals = vm.lua().globals();
        assert_eq!(globals.get::<u32>("shared").expect("count"), 1);
        globals.get::<i64>("drawn").expect("number")
    });
    assert_ne!(drawn[0], drawn[1]);
}
