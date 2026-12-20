//! SixM client DLL: the module loaded into the game process.
//!
//! # Owns
//! The DLL entry point; it wires `sixm-host`, `sixm-gta6` and `sixm-client-core` together.
//!
//! # Must not
//! Hold logic worth a test: an app parses arguments and config, builds the crates' types and runs
//! them.
//! Know native ids, offsets or the loading rules of a layer; those stay in the adapters.
//!
//! # Depends on
//! `sixm-host` for the worker and crash/status spike (behind the `spike` feature, default on
//! until M1 exit).
//!
//! # Entry points
//! `DllMain`: stores `HINSTANCE`, brackets the loader-lock window and spawns the worker thread
//! with `CreateThread`; nothing else runs on process attach (game-adapter.md §3,
//! observability.md §3.5). A developer loader-window fault fires on the first `DllMain`
//! thread-attach notification after crash handling is armed.
#![cfg(all(windows, feature = "spike"))]

use std::ffi::c_void;
use std::ptr::null_mut;

use sixm_host::attach;
use sixm_host::crash;
use sixm_host::crash::loader_window;
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HMODULE};
use windows_sys::Win32::System::Threading::CreateThread;

const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_THREAD_ATTACH: u32 = 2;
const DLL_PROCESS_DETACH: u32 = 0;

/// The DLL entry point.
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    loader_window::enter();
    match reason {
        DLL_PROCESS_ATTACH => {
            attach::store_instance(module);
            // SAFETY: `attach::worker_thread` is a valid thread start routine for the process
            // lifetime; `module` is passed through as an opaque handle value.
            let thread = unsafe {
                CreateThread(
                    null_mut(),
                    0,
                    Some(attach::worker_thread),
                    module as usize as *const c_void,
                    0,
                    null_mut(),
                )
            };
            if thread != 0 {
                // SAFETY: the thread handle is owned by this call and is closed right after
                // creation; the thread keeps running independently.
                unsafe {
                    CloseHandle(thread);
                }
            }
        }
        DLL_THREAD_ATTACH if attach::fault_in_dllmain() && crash::is_armed() => {
            crash::raise_access_violation();
        }
        DLL_PROCESS_DETACH => sixm_host::input::on_process_detach(),
        _ => {}
    }
    loader_window::exit();
    1
}
