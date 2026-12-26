//! What of the helper is Windows' own: the library, the pipes, the keyboard and the end of the
//! process.

use std::ffi::{CStr, c_int, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{FromRawHandle as _, RawHandle};
use std::path::Path;

use cef_dll_sys::{cef_main_args_t, cef_render_handler_t};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, HMODULE, SetHandleInformation};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, ToUnicodeEx,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::input::{ALT, CAPS_LOCK, CONTROL, SHIFT};
use crate::sandbox;
use crate::wire::NO_SANDBOX;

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

/// The pictures are shared textures here, which come with M7-003, so nothing is painted on the CPU.
pub(super) fn set_painting(_: &mut cef_render_handler_t) {}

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
