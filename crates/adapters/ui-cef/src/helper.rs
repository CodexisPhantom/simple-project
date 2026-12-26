//! What `sixm-ui-helper` does: be CEF's browser process for the client, or one of the processes that
//! CEF starts from the same program (ui.md §1 and §8).
//!
//! The browser process runs only with Chromium's sandbox: on Windows the one that CEF's
//! `bootstrap.exe` set up, on Linux the one Chromium builds from user namespaces and seccomp. It talks
//! to the client over two pipes whose handles the command line names, or over the socket that is its
//! input.

mod browser;
#[cfg(target_os = "linux")]
#[path = "helper/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "helper/windows.rs"]
mod os;
mod requests;
mod sys;
mod view;

use std::ffi::{c_int, c_void};
use std::io;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use cef_dll_sys::{cef_log_severity_t, cef_settings_t};

use crate::wire::{self, FromHelper, PROTOCOL, ToHelper};
use sys::Api;

#[cfg(windows)]
pub(crate) use os::{IN_ARGUMENT, OUT_ARGUMENT};

static API: OnceLock<Api> = OnceLock::new();
static TO_GAME: OnceLock<Mutex<os::ToGame>> = OnceLock::new();

/// The whole program. Returns its exit code.
///
/// # Safety
/// `sandbox_info` is what CEF's bootstrap program passed to the entry point of this library, or null.
#[cfg(windows)]
pub unsafe fn run(sandbox_info: *mut c_void) -> c_int {
    start(sandbox_info)
}

/// The whole program. Returns its exit code.
///
/// # Safety
/// `argc` and `argv` are those of `main`.
#[cfg(target_os = "linux")]
pub unsafe fn run(argc: c_int, argv: *mut *mut std::ffi::c_char) -> c_int {
    os::keep_arguments(argc, argv);
    start(std::ptr::null_mut())
}

/// Be what CEF asks of this process: one of its own, or the browser process.
fn start(sandbox_info: *mut c_void) -> c_int {
    let Ok(program) = std::env::current_exe() else {
        return 1;
    };
    let Ok(api) = Api::load(&program.with_file_name(os::LIBRARY)) else {
        return 1;
    };
    let api = *API.get_or_init(|| api);
    let args = os::main_args();
    // SAFETY: CEF reads the command line of this process itself. It returns when a process that it
    // started is done, and at once with -1 in the browser process.
    let code = unsafe { (api.execute_process)(&args, browser::app(), sandbox_info) };
    if code >= 0 {
        return code;
    }
    match converse(&program, sandbox_info) {
        Ok(code) => os::end(code),
        Err(_) => os::end(2),
    }
}

/// The browser process: start CEF when the client says how, then do what it says until it is gone.
fn converse(program: &Path, sandbox_info: *mut c_void) -> io::Result<u32> {
    let (mut from_game, to_game) = os::channel()?;
    let _ = TO_GAME.set(Mutex::new(to_game));
    let (start, _) = wire::read::<ToHelper>(&mut from_game)?;
    let ToHelper::Start {
        protocol,
        log_severity,
        max_fps,
        adapter,
    } = start
    else {
        return Ok(2);
    };
    say(&FromHelper::Hello { protocol: PROTOCOL });
    if protocol != PROTOCOL {
        return Ok(2);
    }
    let refuse = |detail: String| {
        say(&FromHelper::Failed { page: 0, detail });
        Ok(3)
    };
    // No sandbox, no pages: there is no switch for it (ui.md §8).
    if !os::is_set_up(sandbox_info) || std::env::args_os().any(|it| it == "--no-sandbox") {
        return refuse("the sandbox of the browser cannot be set up".to_owned());
    }
    // Set up is not enforced, so it is tried (ui.md §8).
    let cache = data_folder(program).map(|data| data.join("cache"));
    if let Err(why) = os::check_sandbox(cache.as_deref()) {
        say(&FromHelper::Failed {
            page: 0,
            detail: why.to_owned(),
        });
        // Gone at once, the client could see the broken pipe before it reads why.
        while wire::read::<ToHelper>(&mut from_game).is_ok() {}
        return Ok(4);
    }
    browser::MAX_FPS.store(max_fps, std::sync::atomic::Ordering::Relaxed);
    if adapter != 0 {
        let _ = browser::ADAPTER.set(adapter);
    }
    os::use_adapter(adapter);
    if let Err(code) = initialize(program, log_severity, sandbox_info) {
        return refuse(format!("cef_initialize failed with code {code}"));
    }
    loop {
        let Ok((said, body)) = wire::read::<ToHelper>(&mut from_game) else {
            return Ok(0);
        };
        match said {
            ToHelper::Create {
                page,
                resource,
                path,
                ..
            } => requests::create(page, &resource, &path),
            ToHelper::Destroy { page } => {
                view::destroyed(page);
                requests::destroy(page);
            }
            ToHelper::Show {
                page,
                visible,
                x,
                y,
                width,
                height,
                z,
            } => {
                view::show(page, visible, x, y, width, height, z);
                view::changed();
            }
            ToHelper::Resize {
                width,
                height,
                scale,
            } => {
                view::resize(width, height, scale);
                view::changed();
            }
            ToHelper::FrameRate { fps } => {
                browser::MAX_FPS.store(fps, std::sync::atomic::Ordering::Relaxed);
                view::frame_rate(fps);
            }
            ToHelper::Focus { page } => view::focus(page),
            ToHelper::Input { page, input } => view::input(page, &input),
            ToHelper::Send { page } => requests::send(page, &body),
            ToHelper::Reply { request, .. } => requests::reply_arrived(request, body),
            ToHelper::File {
                request,
                found,
                more,
            } => requests::file_arrived(request, found, more, &body),
            ToHelper::Release { texture } => os::released(texture),
            // Only the first message.
            ToHelper::Start { .. } => {}
        }
    }
}

/// `%LOCALAPPDATA%\SixM`: the program lies in `cef\<version>\` of it.
fn data_folder(program: &Path) -> Option<&Path> {
    program.ancestors().nth(3)
}

/// Starts CEF with the settings of ui.md §3. The error is CEF's exit code.
fn initialize(program: &Path, severity: u8, sandbox_info: *mut c_void) -> Result<(), c_int> {
    let bundle = program.parent().ok_or(0)?;
    let version = bundle.file_name().ok_or(0)?;
    let data = data_folder(program).ok_or(0)?;
    let logs = data.join("logs");
    // CEF makes its cache folder, and no other.
    let _ = std::fs::create_dir_all(&logs);
    let mut resources = os::wide(&bundle.join("resources"));
    let mut locales = os::wide(&bundle.join("locales"));
    let mut root = os::wide(&data.join("cache").join("cef").join(version));
    let mut log = os::wide(&logs.join("cef.log"));

    // SAFETY: zero is a valid value of every field: numbers, empty strings and the defaults of the
    // enumerations. No remote debugging port and no other program for CEF's processes, among others.
    let mut settings: cef_settings_t = unsafe { std::mem::zeroed() };
    settings.size = size_of::<cef_settings_t>();
    settings.multi_threaded_message_loop = 1;
    settings.windowless_rendering_enabled = 1;
    // No Chromium switch from outside counts.
    settings.command_line_args_disabled = 1;
    settings.resources_dir_path = sys::string(&mut resources);
    settings.locales_dir_path = sys::string(&mut locales);
    // No `cache_path`: what a page stores stays in memory and goes with this process, so no server
    // reads what the pages of another one kept. The root is for the files of the installation.
    settings.root_cache_path = sys::string(&mut root);
    settings.log_file = sys::string(&mut log);
    settings.log_severity = match severity {
        1 => cef_log_severity_t::LOGSEVERITY_VERBOSE,
        2 => cef_log_severity_t::LOGSEVERITY_INFO,
        3 => cef_log_severity_t::LOGSEVERITY_WARNING,
        4 => cef_log_severity_t::LOGSEVERITY_ERROR,
        _ => cef_log_severity_t::LOGSEVERITY_DISABLE,
    };
    // Verbose or info.
    if severity <= 2 {
        requests::trace_into(&logs.join("requests.log"));
    }
    let args = os::main_args();
    // SAFETY: the structures have their size, the strings live until the call returns, the
    // application lives as long as the process and `sandbox_info` is CEF's own.
    let started = unsafe { (api().initialize)(&args, &settings, browser::app(), sandbox_info) };
    if started == 1 {
        return Ok(());
    }
    // SAFETY: what CEF offers to ask after a start that did not work.
    Err(unsafe { (api().get_exit_code)() })
}

fn api() -> &'static Api {
    #[allow(clippy::expect_used)] // Set before anything of CEF can call back.
    API.get().expect("the library is loaded")
}

/// Tells the client. When it cannot be told, nobody needs this process any more.
fn say(message: &FromHelper) {
    say_with(message, &[]);
}

fn say_with(message: &FromHelper, body: &[u8]) {
    if let Some(to_game) = TO_GAME.get() {
        let mut to_game = to_game.lock().unwrap_or_else(PoisonError::into_inner);
        if wire::write(&mut *to_game, message, body).is_err() {
            os::end(0);
        }
    }
}
