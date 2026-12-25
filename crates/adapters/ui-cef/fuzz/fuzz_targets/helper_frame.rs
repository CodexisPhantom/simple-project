//! The game reads what the browser's process says: any bytes, without a panic and without an
//! allocation that a length in them decides.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sixm_ui_cef::wire::{self, FromHelper};

fuzz_target!(|data: &[u8]| {
    let mut rest = data;
    while wire::read::<FromHelper>(&mut rest).is_ok() {}
});
