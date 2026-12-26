//! `sixm-ui-helper` on Linux: CEF's browser process for the client, and the processes CEF starts from
//! the same program (ui.md §8 and §9). No logic of its own. On Windows the helper is a library that
//! CEF's `bootstrap.exe` loads, and this program does nothing.
// Chromium wants the arguments where the system put them, which `std` does not give.
#![cfg_attr(target_os = "linux", no_main)]

/// # Safety
/// Only the system calls this.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main(
    argc: std::ffi::c_int,
    argv: *mut *mut std::ffi::c_char,
) -> std::ffi::c_int {
    // SAFETY: what the system passed.
    unsafe { sixm_ui_cef::helper::run(argc, argv) }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
