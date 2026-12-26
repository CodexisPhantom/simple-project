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
//! `sixm-host` for the worker, the crash handling and the status file, `sixm-client-core` for the
//! connection to the server, `sixm-proto` for its `Hello`, `sixm-telemetry` for the file of the known
//! servers, `sixm-ui-cef` for the browser of the pages, and `sixm-net` for the id of the build and
//! the outbound QUIC spike 6 probe (behind the `spike` feature, default on until M1 exit).
//!
//! # Entry points
//! `DllMain`: stores `HINSTANCE`, brackets the loader-lock window and spawns the worker thread
//! with `CreateThread`; nothing else runs on process attach (game-adapter.md §3,
//! observability.md §3.5). A developer loader-window fault fires on the first `DllMain`
//! thread-attach notification after crash handling is armed.
#![cfg(all(windows, feature = "spike"))]

use std::error::Error;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::{Arc, OnceLock};

use sixm_client_core::visit::{News, visit_blocking};
use sixm_client_core::{Joins, PageFiles, Play, play};
use sixm_common::Role;
use sixm_game_api::{Game, ModelKey};
use sixm_host::attach;
use sixm_host::crash;
use sixm_host::crash::loader_window;
use sixm_host::launch::{self, Launch};
use sixm_host::present;
use sixm_host::status::{ClientError, ServerState};
use sixm_net::BuildId;
use sixm_net::identity::ServerAddress;
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::paths::{data_dir, known_servers_file};
use sixm_ui_cef::launch::BundleLauncher;
use sixm_ui_cef::{CefBackend, Files};
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HMODULE};
use windows_sys::Win32::System::Threading::CreateThread;

const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_THREAD_ATTACH: u32 = 2;
const DLL_PROCESS_DETACH: u32 = 0;

/// The network's side of the frames of the game, once there are some.
static JOINS: OnceLock<Joins> = OnceLock::new();

/// Plays the sessions with the server in the frames of the game.
fn client_frame(
    registry: &Registry,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
) -> Option<attach::FrameHook> {
    let root = data_dir(Role::Client);
    let (joins, mut play) = play(Arc::new(SystemClock), registry, game, models, root.clone())
        .inspect_err(|error| tracing::error!(%error, "the client does not play"))
        .ok()?;
    JOINS.set(joins).ok()?;
    show_pages(&mut play, root);
    Some(Box::new(move || play.frame()))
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
    let report = launch.report.clone();
    let joining = move || {
        let report = launch.report.clone();
        if let Err(error) = visit_server(launch) {
            tracing::error!(%error, "cannot join the server");
            let error = ClientError::new("not-connected", &error);
            report.server(ServerState::Refused, Some(error));
        }
    };
    let thread = std::thread::Builder::new().name("sixm-net".to_owned());
    if let Err(error) = thread.spawn(joining) {
        let error = ClientError::new("not-connected", &error);
        report.server(ServerState::Refused, Some(error));
    }
}

fn visit_server(launch: Launch) -> Result<(), Box<dyn Error>> {
    let server = ServerAddress::new(&launch.host, launch.port).ok_or("not the name of a server")?;
    let build: BuildId = launch.build.parse()?;
    let Launch {
        mut pass,
        player,
        report,
        ..
    } = launch;
    let hello = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0,
        game_build_timestamp: build.timestamp,
        game_build_hash: build.hash,
        dev_name: Some(player),
        ticket: None,
    };
    // A server reads the ticket if it looks at accounts, and the name of a guest.
    let next = || {
        let ticket = pass.ticket(launch::now())?;
        Some(Hello {
            ticket,
            ..hello.clone()
        })
    };
    let joins = JOINS.get().ok_or("the client has no tick of the game")?;
    visit_blocking(&server, next, &known_servers_file(), joins, |news| {
        tracing::info!(?news, %server, "server");
        let (state, trouble) = match news {
            News::Connecting => (ServerState::Connecting, None),
            News::Connected => (ServerState::Connected, None),
            News::Refused(trouble) => (ServerState::Refused, Some(trouble)),
            News::Ended(trouble) => (ServerState::None, Some(trouble)),
        };
        let error = trouble.map(|trouble| ClientError {
            fingerprint: trouble.key.map(|key| key.to_string()),
            ..ClientError::new(trouble.code, &trouble.message)
        });
        report.server(state, error);
    })?;
    Ok(())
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
