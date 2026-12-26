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
//! `sixm-host` for the worker, the crash handling, the status file and the sessions with the server,
//! `sixm-client-core` for the connection to it, `sixm-telemetry` for the file of the known servers,
//! and `sixm-net` for the outbound QUIC spike 6 probe (behind the `spike` feature, default on until M1
//! exit).
//!
//! # Entry points
//! `DllMain`: stores `HINSTANCE`, brackets the loader-lock window and spawns the worker thread
//! with `CreateThread`; nothing else runs on process attach (game-adapter.md §3,
//! observability.md §3.5). A developer loader-window fault fires on the first `DllMain`
//! thread-attach notification after crash handling is armed.
#![cfg(all(windows, feature = "spike"))]

use std::ffi::c_void;
use std::ptr::null_mut;

use sixm_client_core::visit::visit_blocking;
use sixm_host::attach;
use sixm_host::crash;
use sixm_host::crash::loader_window;
use sixm_host::launch::{self, Launch};
use sixm_host::session;
use sixm_telemetry::paths::known_servers_file;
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
            attach::set_after_load_hook(spike_after_load);
            launch::set_connector(join_server);
            attach::set_frame_hook(session::client_frame);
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

/// Joins the server of the launch file, on a thread of its own.
fn join_server(launch: Launch) {
    session::join(launch, |server, hello, joins, tell| {
        visit_blocking(server, hello, &known_servers_file(), joins, tell)
    });
}

/// Spike 6 hook: run the outbound QUIC probe after the worker reaches `in_game` when
/// `SIXM_SPIKE_NET` names a target address (for example `192.168.1.123:30210`).
fn spike_after_load(flush: &dyn Fn()) {
    let Ok(target) = std::env::var("SIXM_SPIKE_NET") else {
        return;
    };
    let target = match target.parse::<std::net::SocketAddr>() {
        Ok(target) => target,
        Err(error) => {
            tracing::warn!(%target, %error, "spike6 ignoring SIXM_SPIKE_NET: not a socket address");
            return;
        }
    };
    tracing::info!(
        %target,
        duration_s = sixm_net::probe::PROBE_DURATION.as_secs(),
        hz = sixm_net::probe::PROBE_RATE_HZ,
        "spike6 probe starting"
    );
    flush();
    let report = sixm_net::probe::run_probe_blocking(target, sixm_net::probe::PROBE_DURATION);
    tracing::info!("{}", report.summary());
    flush();
}
