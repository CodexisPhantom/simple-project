//! SixM client DLL: the module loaded into the game process.
//!
//! # Owns
//! The DLL entry point; it wires `sixm-host`, `sixm-gta6`, `sixm-client-core` and the browser of the
//! pages together.
//!
//! # Must not
//! Hold logic worth a test: an app parses arguments and config, builds the crates' types and runs
//! them.
//! Know native ids, offsets or the loading rules of a layer; those stay in the adapters.
//!
//! # Depends on
//! `sixm-host` for the worker, the crash handling, the status file and the sessions with the server,
//! `sixm-client-core` for the connection to it, `sixm-telemetry` for the file of the known servers,
//! `sixm-ui-cef` for the browser of the pages, and `sixm-net` for the outbound QUIC spike 6 probe
//! (behind the `spike` feature, default on until M1 exit).
//!
//! # Entry points
//! `DllMain`: stores `HINSTANCE`, brackets the loader-lock window and spawns the worker thread
//! with `CreateThread`; nothing else runs on process attach (game-adapter.md §3,
//! observability.md §3.5). A developer loader-window fault fires on the first `DllMain`
//! thread-attach notification after crash handling is armed.
#![cfg(all(windows, feature = "spike"))]

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;

use sixm_client_core::visit::visit_blocking;
use sixm_client_core::{PageFiles, Play};
use sixm_game_api::{Game, ModelKey};
use sixm_host::attach;
use sixm_host::crash;
use sixm_host::crash::loader_window;
use sixm_host::launch::{self, Launch};
use sixm_host::present;
use sixm_host::session;
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::paths::known_servers_file;
use sixm_ui_cef::launch::BundleLauncher;
use sixm_ui_cef::{CefBackend, Files};
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HMODULE};
use windows_sys::Win32::System::Threading::CreateThread;

const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_THREAD_ATTACH: u32 = 2;
const DLL_PROCESS_DETACH: u32 = 0;

/// Plays the sessions with the server in the frames of the game, with the pages of the resources.
fn client_frame(
    registry: &Registry,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
) -> Option<attach::FrameHook> {
    session::client_frame_with(registry, game, models, show_pages)
}

/// The files of the pages of the resources that run, for the browser.
struct Served(PageFiles);

impl Files for Served {
    fn read(&self, resource: &str, path: &str) -> Option<Vec<u8>> {
        self.0.read(resource, path)
    }
}

/// CEF draws the pages, out of the bundle that the launcher installed below `root`. Nothing of it is
/// looked at before a resource asks for a page.
fn show_pages(play: &mut Play, root: PathBuf) {
    let launcher = Arc::new(BundleLauncher::new(root));
    let frames = play.show_pages_with(Box::new(move |files| {
        Box::new(CefBackend::new(
            launcher.clone(),
            Arc::new(Served(files)),
            present::game_adapter,
            Arc::new(SystemClock),
        ))
    }));
    if let Err(error) = present::attach_frame_source(frames) {
        tracing::warn!(%error, "the pages are not drawn");
    }
}

/// The DLL entry point.
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    loader_window::enter();
    match reason {
        DLL_PROCESS_ATTACH => {
            attach::store_instance(module);
            attach::set_after_load_hook(spike_after_load);
            launch::set_connector(join_server);
            attach::set_frame_hook(client_frame);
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
