#![no_main]

use libfuzzer_sys::fuzz_target;

// Fuzz target 6 (security.md §6): every host function with arbitrary arguments, every capability
// granted, then arbitrary bytes from the network and the console.
fuzz_target!(|data: &[u8]| sixm_scripting_fuzz::host_function(data));
