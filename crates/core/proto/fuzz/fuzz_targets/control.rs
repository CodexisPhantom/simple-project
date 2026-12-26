#![no_main]

use libfuzzer_sys::fuzz_target;
use sixm_proto::{encode_control, read_control};

// Fuzz target for the control stream (networking.md §2.4): what either end reads off it. Bytes
// are a typed error or a message within the caps, which can be sent again.
fuzz_target!(|data: &[u8]| {
    if let Ok(message) = read_control(data) {
        let again = encode_control(&message).expect("what was read is within the caps");
        read_control(&again).expect("and reads again");
    }
});
