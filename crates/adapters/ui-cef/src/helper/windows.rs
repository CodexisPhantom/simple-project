//! What of the helper is Windows' own: the library, the pipes, the keyboard, the shared textures and
//! the end of the process.

use std::ffi::{CStr, c_int, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{FromRawHandle as _, RawHandle};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use cef_dll_sys::{
    cef_accelerated_paint_info_t, cef_browser_t, cef_main_args_t, cef_paint_element_type_t,
    cef_rect_t, cef_render_handler_t,
};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, HMODULE, SetHandleInformation};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, ToUnicodeEx,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::browser::{ADAPTER, release};
use super::{say, view};
use crate::input::{ALT, CAPS_LOCK, CONTROL, SHIFT};
use crate::paint::{self, Painter};
use crate::sandbox;
use crate::wire::{FromHelper, NO_SANDBOX};

/// The arguments that name the pipes, each followed by the number of a handle.
pub(crate) const IN_ARGUMENT: &str = "--sixm-in=";
pub(crate) const OUT_ARGUMENT: &str = "--sixm-out=";

/// The file name of CEF's library.
pub(super) const LIBRARY: &str = "libcef.dll";
/// What `cef_api_hash` answers on Windows for the API version that the types are of
/// (`cef_api_versions.h` of CEF).
pub(super) const API_HASH: &CStr = c"30117326d4dc19db39e31a890ef52c85b8680e76";

/// Switches of Chromium that only this system needs.
pub(super) const SWITCHES: &[(&str, &str)] = &[];

/// What the client hears.
pub(super) type ToGame = File;

/// A loaded library. It is never unloaded: CEF does not survive that.
pub(super) type Library = HMODULE;

/// Loads the library at `path`, which has to be absolute.
pub(super) fn open_library(path: &Path) -> io::Result<Library> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` ends in a zero and outlives the call. The path is absolute, so no other folder
    // is searched for the library, and with this flag its own folder is where its imports are.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), 0, LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(module)
}

/// The address of the export `name`.
pub(super) fn symbol(module: Library, name: &CStr) -> Option<*const c_void> {
    // SAFETY: the module is loaded and the name ends in a zero.
    let address = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
    Some(address as *const c_void)
}

/// The arguments that CEF starts with: the program of this process.
pub(super) fn main_args() -> cef_main_args_t {
    // SAFETY: null asks for the module of the program itself.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    cef_main_args_t {
        instance: cef_dll_sys::HINSTANCE(module as *mut _),
    }
}

/// The pipes that the command line names: what the client says, and what it hears.
pub(super) fn channel() -> io::Result<(Box<dyn Read>, ToGame)> {
    Ok((Box::new(pipe(IN_ARGUMENT)?), pipe(OUT_ARGUMENT)?))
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

/// Whether the program that started this one set up what CEF needs for its sandbox.
pub(super) fn is_set_up(sandbox_info: *mut c_void) -> bool {
    !sandbox_info.is_null()
}

/// Whether the sandbox restricts anything here, tried in `cache`. The error says why not.
pub(super) fn check_sandbox(cache: Option<&Path>) -> Result<(), &'static str> {
    let is_enforced = cache.is_some_and(|cache| {
        let _ = std::fs::create_dir_all(cache);
        sandbox::check(cache)
    });
    is_enforced.then_some(()).ok_or(NO_SANDBOX)
}

/// Whether the paints are asked for as shared textures: not on an adapter that draws on the CPU.
static SHARES_TEXTURES: AtomicBool = AtomicBool::new(true);
static PAINTER: Mutex<Option<Painter>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Looks at the adapter of the game, before CEF starts.
pub(super) fn use_adapter(adapter: u64) {
    // On a software adapter Chromium makes no shared picture, and ends its GPU process until it
    // gives up on the whole browser (ui.md §3). Without them it paints on the CPU.
    if paint::is_software(adapter).unwrap_or(false) {
        SHARES_TEXTURES.store(false, Ordering::Relaxed);
        let text = "the adapter draws on the CPU: the pages run, and nothing of them is shown";
        say(&FromHelper::Log {
            text: text.to_owned(),
        });
    }
}

pub(super) fn shares_textures() -> bool {
    SHARES_TEXTURES.load(Ordering::Relaxed)
}

/// Takes the pictures from CEF, as shared textures.
pub(super) fn set_painting(render: &mut cef_render_handler_t) {
    render.on_accelerated_paint = Some(accelerated_paint);
    render.on_paint = Some(cpu_paint);
}

/// The view, painted on the GPU.
///
/// shortcut: a popup (the list of a `<select>`) is not drawn. Lay its texture over the view when a
/// page needs one.
unsafe extern "C" fn accelerated_paint(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    element: cef_paint_element_type_t,
    _: usize,
    _: *const cef_rect_t,
    info: *const cef_accelerated_paint_info_t,
) {
    // SAFETY: CEF passes the description of the paint, or nothing.
    if let Some(info) = unsafe { info.as_ref() }
        && element == cef_paint_element_type_t::PET_VIEW
    {
        painted(info.shared_texture_handle);
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}

/// The view, painted on the CPU: the GPU cannot be used. It is not shown, and the client is told.
unsafe extern "C" fn cpu_paint(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    element: cef_paint_element_type_t,
    _: usize,
    _: *const cef_rect_t,
    _: *const c_void,
    _: c_int,
    _: c_int,
) {
    if element == cef_paint_element_type_t::PET_VIEW {
        say(&FromHelper::CpuPaint { page: 0 });
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}

/// The browser painted the view into the texture behind `source`, which lives until this returns.
fn painted(source: RawHandle) {
    let after = view::drawn();
    let mut said = Vec::new();
    let copied = {
        let mut painter = lock(&PAINTER);
        let made = match painter.take() {
            Some(it) => Ok(it),
            None => Painter::new(ADAPTER.get().copied().unwrap_or(0)),
        };
        made.and_then(|it| painter.insert(it).paint(source, after, &mut said))
    };
    said.iter().for_each(say);
    if let Err(text) = copied {
        say(&FromHelper::Log { text });
    }
}

/// The client gave back a texture.
pub(super) fn released(texture: u64) {
    let is_due = lock(&PAINTER)
        .as_mut()
        .is_some_and(|it| it.release(texture));
    if is_due {
        view::repaint();
    }
}

/// A path for CEF.
pub(super) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().collect()
}

/// Ends this process, and CEF's processes with it: the job of the client holds them all.
///
/// shortcut: without `CefShutdown`, so what a page stored in its last moments may be lost. Close the
/// browser and shut down when pages keep something that matters.
pub(super) fn end(code: u32) -> ! {
    // SAFETY: ends this process. No code of it runs afterwards, so CEF's threads cannot trip over
    // what an orderly exit would take from under them.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}

fn scan_code(code: u16) -> u32 {
    // SAFETY: takes numbers.
    unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_VSC_EX) }
}

/// The `native_key_code` of a key: the `lParam` of the message Windows would have sent.
pub(super) fn native_key(code: u16, down: bool) -> c_int {
    let scan = scan_code(code);
    let extended = u32::from(scan & 0xff00 != 0) << 24;
    let released = if down { 0 } else { 0xc000_0000 };
    (1 | ((scan & 0xff) << 16) | extended | released) as c_int
}

/// What the key types with what is held, in the layout of the window in front: the game's.
pub(super) fn typed(code: u16, modifiers: u32) -> Vec<u16> {
    let scan = scan_code(code);
    let mut state = [0u8; 256];
    let held: [(u32, usize, u8); 4] = [
        (SHIFT, 0x10, 0x80),
        (CONTROL, 0x11, 0x80),
        (ALT, 0x12, 0x80),
        (CAPS_LOCK, 0x14, 0x01),
    ];
    for (flag, key, value) in held {
        if modifiers & flag != 0 {
            state[key] = value;
        }
    }
    let mut text = [0u16; 8];
    // SAFETY: the state has 256 bytes and the buffer the length that is given. A dead key stays in
    // the state of this thread for the next one, as in any program.
    let count = unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(
            GetForegroundWindow(),
            std::ptr::null_mut(),
        ));
        ToUnicodeEx(
            u32::from(code),
            scan,
            state.as_ptr(),
            text.as_mut_ptr(),
            text.len() as c_int,
            0,
            layout,
        )
    };
    let count = usize::try_from(count).unwrap_or(0).min(text.len());
    // Enter types too. The other controls are the browser's to handle from the key.
    let types = |it: &u16| (*it >= 0x20 && *it != 0x7f) || *it == u16::from(b'\r');
    text[..count].iter().copied().filter(types).collect()
}
