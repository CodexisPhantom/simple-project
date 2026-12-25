//! `sixm-ui-helper.dll`: the entry point that CEF's `bootstrap.exe`, named `sixm-ui-helper.exe` in the
//! browser bundle, loads and calls (ui.md §8). No logic of its own.
#![cfg(windows)]

use std::ffi::{c_int, c_void};

/// The entry point of `cef_sandbox_win.h` for a program without a console. The bootstrap program has
/// set up the sandbox and passes what CEF needs of it.
///
/// # Safety
/// Only the bootstrap program calls this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn RunWinMain(
    _instance: *mut c_void,
    _command_line: *const u16,
    _show: c_int,
    sandbox_info: *mut c_void,
    _version_info: *const c_void,
) -> c_int {
    // SAFETY: what the bootstrap program passed.
    unsafe { sixm_ui_cef::helper::run(sandbox_info) }
}
