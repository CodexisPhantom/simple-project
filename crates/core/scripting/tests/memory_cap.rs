//! A state that wants more memory than it may have (scripting.md §4.3).

mod common;

use common::{roomy, run, vm};
use sixm_scripting::{Config, ErrorKind};

const LEAK: &str = "local all = {}\nwhile true do\n  all[#all + 1] = { #all }\nend";

fn four_mib() -> Config {
    Config {
        max_memory_server: 4 << 20,
        ..roomy()
    }
}

#[test]
fn a_script_that_fills_its_state_ends_and_the_host_goes_on() {
    let full = vm(&four_mib());
    let error = run(&full, 1, LEAK).expect_err("memory");
    assert_eq!(error.kind, ErrorKind::MemoryLimit);
    assert_eq!(error.message, "memory limit exceeded (4 MiB)");
    // In the loop, though not at the very allocation.
    assert!(error.trace.contains("server/main.lua:"), "{}", error.trace);
    assert_eq!(&*error.file, "server/main.lua");
    assert!((2..=4).contains(&error.line), "{error}");

    // What it held is garbage now, so the same state works again, and so does another one.
    run(&full, 2, "kept = ('x'):rep(100000)").expect("room again");
    run(&vm(&four_mib()), 1, "x = 1").expect("another state");
    assert!(!full.is_hopeless(), "once is a spike");
    run(&full, 3, LEAK).expect_err("memory");
    run(&full, 4, LEAK).expect_err("memory");
    assert!(full.is_hopeless(), "three times are a leak");
}

#[test]
fn a_script_may_catch_it_and_coroutines_that_filled_the_state_can_be_closed() {
    let vm = vm(&four_mib());
    let source = r#"
        local function leak()
            local all = {}
            while true do all[#all + 1] = { #all } end
        end
        for _ = 1, 5 do
            local thread = coroutine.create(leak)
            local ok, why = coroutine.resume(thread)
            assert(not ok and tostring(why):find("not enough memory"), why)
            coroutine.close(thread)
            assert(not pcall(leak))
        end
    "#;
    if let Err(error) = run(&vm, 1, source) {
        panic!("{error}\n{}", error.trace);
    }
}
