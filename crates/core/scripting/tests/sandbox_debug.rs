//! What is left of the `debug` library (scripting.md §4.2).

mod common;

use common::{roomy, run, vm};

#[test]
fn a_script_sees_its_own_trace_and_nothing_of_its_frames() {
    let vm = vm(&roomy());
    let source = r#"
        for _, gone in ipairs {
            "sethook", "gethook", "getlocal", "setlocal", "getupvalue", "setupvalue", "upvalueid",
            "upvaluejoin", "getuservalue", "setuservalue", "getregistry", "getmetatable",
            "setmetatable",
        } do
            assert(debug[gone] == nil, gone)
        end

        local function inner() return debug.traceback("why"), debug.getinfo(1) end
        local trace, info = inner()
        assert(trace:find("^why\n"), trace)
        assert(trace:find("races/server/main.lua:10 function inner", 1, true), trace)
        assert(trace:find("races/server/main.lua:11", 1, true), trace)

        local allowed = { currentline = 10, source = "@races/server/main.lua", what = "Lua",
            short_src = "races/server/main.lua", name = "inner", nups = 0 }
        for field, value in pairs(info) do
            assert(allowed[field] == value, field .. " = " .. tostring(value))
        end
        assert(info.currentline == 10 and info.source and info.name and info.nups)

        -- What asks for more gets no more, and neither does a function.
        for _, info in ipairs { debug.getinfo(1, "fLnSltur"), debug.getinfo(inner, "f") } do
            for field in pairs(info) do assert(allowed[field], field) end
        end
        assert(debug.getinfo(inner).source == "@races/server/main.lua")
        assert(debug.getinfo(99) == nil and debug.getinfo(-1) == nil)
        assert(not pcall(debug.getinfo, {}))

    "#;
    if let Err(error) = run(&vm, 1, source) {
        panic!("{error}\n{}", error.trace);
    }
}
