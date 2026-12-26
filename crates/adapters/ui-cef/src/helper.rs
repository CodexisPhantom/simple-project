//! What `sixm-ui-helper` does: be CEF's browser process for the client, or one of the processes that
//! CEF starts from the same program (ui.md §1 and §8).
//!
//! The browser process runs only with the sandbox that CEF's `bootstrap.exe` set up. It talks to the
//! client over the two pipes whose handles the command line names.

mod browser;
mod requests;
mod sys;
mod view;

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{FromRawHandle as _, RawHandle};
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use cef_dll_sys::{cef_log_severity_t, cef_settings_t};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::wire::{self, FromHelper, NO_SANDBOX, PROTOCOL, ToHelper};
use crate::{paint, sandbox};
use sys::Api;

/// The arguments that name the pipes, each followed by the number of a handle.
pub(crate) const IN_ARGUMENT: &str = "--sixm-in=";
pub(crate) const OUT_ARGUMENT: &str = "--sixm-out=";

static API: OnceLock<Api> = OnceLock::new();
static TO_GAME: OnceLock<Mutex<File>> = OnceLock::new();

/// The whole program. Returns its exit code.
///
/// # Safety
/// `sandbox_info` is what CEF's bootstrap program passed to the entry point of this library, or null.
pub unsafe fn run(sandbox_info: *mut c_void) -> c_int {
    let Ok(program) = std::env::current_exe() else {
        return 1;
    };
    let Ok(api) = Api::load(&program.with_file_name("libcef.dll")) else {
        return 1;
    };
    let api = *API.get_or_init(|| api);
    let args = sys::main_args();
    // SAFETY: CEF reads the command line of this process itself. It returns when a process that it
    // started is done, and at once with -1 in the browser process.
    let code = unsafe { (api.execute_process)(&args, browser::app(), sandbox_info) };
    if code >= 0 {
        return code;
    }
    match converse(&program, sandbox_info) {
        Ok(code) => end(code),
        Err(_) => end(2),
    }
}

/// The browser process: start CEF when the client says how, then do what it says until it is gone.
fn converse(program: &Path, sandbox_info: *mut c_void) -> io::Result<u32> {
    let mut from_game = pipe(IN_ARGUMENT)?;
    let _ = TO_GAME.set(Mutex::new(pipe(OUT_ARGUMENT)?));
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
    if sandbox_info.is_null() || std::env::args_os().any(|it| it == "--no-sandbox") {
        return refuse("the sandbox of the browser cannot be set up".to_owned());
    }
    // Set up is not enforced, so it is tried (ui.md §8).
    let cache = data_folder(program).map(|data| data.join("cache"));
    let is_enforced = cache.is_some_and(|cache| {
        let _ = std::fs::create_dir_all(&cache);
        sandbox::check(&cache)
    });
    if !is_enforced {
        say(&FromHelper::Failed {
            page: 0,
            detail: NO_SANDBOX.to_owned(),
        });
        // Gone at once, the client could see the broken pipe before it reads why.
        while wire::read::<ToHelper>(&mut from_game).is_ok() {}
        return Ok(4);
    }
    browser::MAX_FPS.store(max_fps, std::sync::atomic::Ordering::Relaxed);
    if adapter != 0 {
        let _ = browser::ADAPTER.set(adapter);
    }
    // On a software adapter Chromium makes no shared picture, and ends its GPU process until it
    // gives up on the whole browser (ui.md §3). Without them it paints on the CPU.
    if paint::is_software(adapter).unwrap_or(false) {
        browser::SHARES_TEXTURES.store(false, std::sync::atomic::Ordering::Relaxed);
        let text = "the adapter draws on the CPU: the pages run, and nothing of them is shown";
        say(&FromHelper::Log {
            text: text.to_owned(),
        });
    }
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
            ToHelper::Release { texture } => view::released(texture),
            // Only the first message.
            ToHelper::Start { .. } => {}
        }
    }
}

/// The pipe whose handle follows `argument` on the command line.
fn pipe(argument: &str) -> io::Result<File> {
    let handle = std::env::args_os()
        .filter_map(|it| it.into_string().ok())
        .find_map(|it| it.strip_prefix(argument)?.parse::<isize>().ok())
        .filter(|it| *it > 0)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // No process of CEF gets it. SAFETY: a call on a number, which fails when it is no handle.
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the client passed this handle for us alone, and it is taken once.
    Ok(unsafe { File::from_raw_handle(handle as RawHandle) })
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
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().collect() };
    let mut resources = wide(&bundle.join("resources"));
    let mut locales = wide(&bundle.join("locales"));
    let mut root = wide(&data.join("cache").join("cef").join(version));
    let mut log = wide(&logs.join("cef.log"));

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
    let args = sys::main_args();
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
            end(0);
        }
    }
}

/// Ends this process, and CEF's processes with it.
///
/// shortcut: without `CefShutdown`, so what a page stored in its last moments may be lost. Close the
/// browser and shut down when pages keep something that matters.
fn end(code: u32) -> ! {
    // SAFETY: ends this process. No code of it runs afterwards, so CEF's threads cannot trip over
    // what an orderly exit would take from under them.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}
