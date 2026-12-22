#![no_main]

use libfuzzer_sys::fuzz_target;

// Fuzz target 5 (security.md §6): arbitrary text as a script, and as a chunk for `load`.
fuzz_target!(|data: &[u8]| sixm_scripting_fuzz::lua_chunk(data));
