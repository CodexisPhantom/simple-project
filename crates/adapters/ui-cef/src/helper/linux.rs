//! What of the helper is Linux's own: the library, the socket to the client, the keyboard, the
//! pictures that go through memory and the end of the process (ui.md §9).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use cef_dll_sys::{
    cef_browser_t, cef_main_args_t, cef_paint_element_type_t, cef_rect_t, cef_render_handler_t,
};
use rustix::event::{PollFd, PollFlags, poll};
use sixm_telemetry::{Clock as _, SystemClock};

use super::browser::release;
use super::requests;
use crate::input::{ALT, CAPS_LOCK, CONTROL, SHIFT};
use crate::picture::{self, Rect, Writer};
use crate::sandbox;

/// The file name of CEF's library.
pub(super) const LIBRARY: &str = "libcef.so";
/// What `cef_api_hash` answers on Linux for the API version that the types are of
/// (`cef_api_versions.h` of CEF).
pub(super) const API_HASH: &CStr = c"8897ebe542a667ae7611766e9f5be0d6d3d4d471";
/// No window system, no graphics card, which the game has, and no keyring of the desktop.
pub(super) const SWITCHES: &[(&str, &str)] = &[
    ("ozone-platform", "headless"),
    ("disable-gpu", ""),
    ("disable-gpu-compositing", ""),
    ("password-store", "basic"),
];

/// What the client hears. A socket, so that writing to a client that is gone raises no signal.
pub(super) type ToGame = UnixStream;

/// A loaded library. It is never unloaded: CEF does not survive that.
pub(super) type Library = *mut c_void;

static ARGC: AtomicUsize = AtomicUsize::new(0);
static ARGV: AtomicPtr<*mut c_char> = AtomicPtr::new(std::ptr::null_mut());
static PICTURES: Mutex<Option<Writer>> = Mutex::new(None);
static PAINTED: Mutex<Painted> = Mutex::new(Painted {
    since: 0,
    pictures: 0,
    total: 0,
    longest: 0,
});

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps the arguments of `main`. Chromium writes the titles of its processes into that very memory,
/// so a copy does not do.
pub(super) fn keep_arguments(argc: c_int, argv: *mut *mut c_char) {
    ARGC.store(usize::try_from(argc).unwrap_or(0), Ordering::Relaxed);
    ARGV.store(argv, Ordering::Relaxed);
}

/// The arguments that CEF starts with.
pub(super) fn main_args() -> cef_main_args_t {
    cef_main_args_t {
        argc: ARGC.load(Ordering::Relaxed) as c_int,
        argv: ARGV.load(Ordering::Relaxed),
    }
}

/// Loads the library at `path`, which has to be absolute.
pub(super) fn open_library(path: &Path) -> io::Result<Library> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: the path ends in a zero and is absolute, so no folder is searched for the library. What
    // it imports are libraries of the system.
    let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if library.is_null() {
        // SAFETY: after a failed `dlopen` it is a string, or null.
        let why = unsafe { libc::dlerror() };
        // SAFETY: what is not null ends in a zero and lives until the next call of the loader.
        let why = (!why.is_null()).then(|| unsafe { CStr::from_ptr(why) });
        return Err(io::Error::other(format!("{why:?}")));
    }
    Ok(library)
}

/// The address of the export `name`.
pub(super) fn symbol(library: Library, name: &CStr) -> Option<*const c_void> {
    // SAFETY: the library is loaded and the name ends in a zero.
    let address = unsafe { libc::dlsym(library, name.as_ptr()) };
    (!address.is_null()).then_some(address.cast_const())
}

/// The socket that is the helper's input: what the client says, and what it hears. The memory for the
/// pictures comes with the first bytes.
pub(super) fn channel() -> io::Result<(Box<dyn Read>, ToGame)> {
    // A group of its own, so that ending it ends every process of CEF too.
    let _ = rustix::process::setpgid(None, None);
    let socket = UnixStream::from(rustix::io::fcntl_dupfd_cloexec(io::stdin(), 3)?);
    // Nothing that CEF starts gets the socket, and nothing that it prints goes into it.
    let null = File::options().read(true).write(true).open("/dev/null")?;
    rustix::stdio::dup2_stdin(&null)?;
    rustix::stdio::dup2_stdout(&null)?;
    rustix::stdio::dup2_stderr(&null)?;
    let mut first = vec![0; 8];
    let (got, memory) = picture::receive(&socket, &mut first)?;
    first.truncate(got);
    let memory = memory.ok_or_else(|| io::Error::other("no memory for the pictures came"))?;
    *lock(&PICTURES) = Some(Writer::new(picture::open(memory.as_fd())?));
    watch(socket.try_clone()?)?;
    let rest = socket.try_clone()?;
    Ok((Box::new(io::Cursor::new(first).chain(rest)), socket))
}

/// Ends the helper as soon as the client's end of the socket is closed, whatever the other threads
/// do: the client may be killed, and the browser may hang.
fn watch(socket: UnixStream) -> io::Result<()> {
    std::thread::Builder::new()
        .name("sixm-ui-client-gone".to_owned())
        .spawn(move || {
            // A hang-up is reported without being asked for, and nothing else is.
            let mut socket = [PollFd::new(&socket, PollFlags::empty())];
            while poll(&mut socket, None) == Err(rustix::io::Errno::INTR) {}
            end(0);
        })?;
    Ok(())
}

/// Whether the program that started this one set up what CEF needs for its sandbox: Chromium does
/// that by itself here.
pub(super) fn is_set_up(_: *mut c_void) -> bool {
    true
}

/// Whether the sandbox can be had here. The error says why not.
pub(super) fn check_sandbox(_: Option<&Path>) -> Result<(), &'static str> {
    sandbox::check()
}

/// A path for CEF.
pub(super) fn wide(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

/// Ends this process, and CEF's processes with it.
///
/// shortcut: without `CefShutdown`, so what a page stored in its last moments may be lost. Close the
/// browser and shut down when pages keep something that matters.
pub(super) fn end(code: u32) -> ! {
    let has_children = !matches!(
        rustix::process::wait(rustix::process::WaitOptions::NOHANG),
        Err(rustix::io::Errno::CHILD)
    );
    // The group is ours only if we made it: never the one of who started us.
    if has_children && rustix::process::getpgrp() == rustix::process::getpid() {
        let _ = rustix::process::kill_current_process_group(rustix::process::Signal::KILL);
    }
    // SAFETY: ends this process without running the handlers of exit, which CEF's threads could trip
    // over.
    unsafe { libc::_exit(code as c_int) }
}

/// The key of a US keyboard behind a key code of Windows: its key code of X11, which Chromium reads
/// the `code` and the `key` of a page from, and what it types alone and with Shift.
///
/// shortcut: a US layout, whatever the player's is. Take the text from the client when PengVIn gives
/// it (`UiInput::Commit`).
fn key(code: u16) -> (u8, Option<(u8, u8)>) {
    const LETTERS: [u8; 26] = [
        38, 56, 54, 40, 26, 41, 42, 43, 31, 44, 45, 46, 58, 57, 32, 33, 24, 27, 39, 28, 30, 55, 25,
        53, 29, 52,
    ];
    const SHIFTED_DIGITS: &[u8; 10] = b")!@#$%^&*(";
    const PAD: [u8; 10] = [90, 87, 88, 89, 83, 84, 85, 79, 80, 81];
    let at = |first: u16| usize::from(code - first);
    let types = |x11, plain: u8, shifted: u8| (x11, Some((plain, shifted)));
    match code {
        0x30..=0x39 => {
            let x11 = if code == 0x30 { 19 } else { 9 + at(0x30) as u8 };
            types(x11, code as u8, SHIFTED_DIGITS[at(0x30)])
        }
        0x41..=0x5A => types(LETTERS[at(0x41)], code as u8 + 32, code as u8),
        0x60..=0x69 => types(PAD[at(0x60)], b'0' + at(0x60) as u8, b'0' + at(0x60) as u8),
        0x70..=0x79 => (67 + at(0x70) as u8, None),
        0x7A => (95, None),
        0x7B => (96, None),
        0x0D => types(36, b'\r', b'\r'),
        0x20 => types(65, b' ', b' '),
        0x6A => types(63, b'*', b'*'),
        0x6B => types(86, b'+', b'+'),
        0x6D => types(82, b'-', b'-'),
        0x6E => types(91, b'.', b'.'),
        0x6F => types(106, b'/', b'/'),
        0xBA => types(47, b';', b':'),
        0xBB => types(21, b'=', b'+'),
        0xBC => types(59, b',', b'<'),
        0xBD => types(20, b'-', b'_'),
        0xBE => types(60, b'.', b'>'),
        0xBF => types(61, b'/', b'?'),
        0xC0 => types(49, b'`', b'~'),
        0xDB => types(34, b'[', b'{'),
        0xDC => types(51, b'\\', b'|'),
        0xDD => types(35, b']', b'}'),
        0xDE => types(48, b'\'', b'"'),
        0x08 => (22, None),
        0x09 => (23, None),
        0x10 | 0xA0 => (50, None),
        0xA1 => (62, None),
        0x11 | 0xA2 => (37, None),
        0xA3 => (105, None),
        0x12 | 0xA4 => (64, None),
        0xA5 => (108, None),
        0x13 => (127, None),
        0x14 => (66, None),
        0x1B => (9, None),
        0x21 => (112, None),
        0x22 => (117, None),
        0x23 => (115, None),
        0x24 => (110, None),
        0x25 => (113, None),
        0x26 => (111, None),
        0x27 => (114, None),
        0x28 => (116, None),
        0x2D => (118, None),
        0x2E => (119, None),
        0x5B => (133, None),
        0x5C => (134, None),
        0x5D => (135, None),
        0x90 => (77, None),
        0x91 => (78, None),
        _ => (0, None),
    }
}

/// The `native_key_code` of a key.
pub(super) fn native_key(code: u16, _down: bool) -> c_int {
    c_int::from(key(code).0)
}

/// What the key types with what is held.
pub(super) fn typed(code: u16, modifiers: u32) -> Vec<u16> {
    let Some((plain, shifted)) = key(code).1 else {
        return Vec::new();
    };
    if modifiers & (CONTROL | ALT) != 0 {
        return Vec::new();
    }
    let is_letter = plain.is_ascii_lowercase();
    let is_capital = is_letter && modifiers & CAPS_LOCK != 0;
    let is_shifted = (modifiers & SHIFT != 0) != is_capital;
    vec![u16::from(if is_shifted { shifted } else { plain })]
}

/// The pictures go through memory, whatever the game draws on.
pub(super) fn use_adapter(_: u64) {}

/// Only Windows has textures that another process can open. Without them CEF paints on the CPU.
pub(super) fn shares_textures() -> bool {
    false
}

/// No texture is ever named to the client.
pub(super) fn released(_: u64) {}

/// Takes the pictures from CEF, which paints on the CPU.
pub(super) fn set_painting(render: &mut cef_render_handler_t) {
    render.on_paint = Some(on_paint);
}

/// What painting cost in the last second, for the log.
struct Painted {
    since: i64,
    pictures: u32,
    total: i64,
    longest: i64,
}

impl Painted {
    fn add(&mut self, started: i64, now: i64) {
        self.pictures += 1;
        self.total += now - started;
        self.longest = self.longest.max(now - started);
        if now - self.since < 1_000_000 {
            return;
        }
        let (pictures, longest) = (self.pictures, self.longest);
        let mean = self.total / i64::from(pictures);
        requests::trace(|| {
            format!("painted {pictures} pictures, {mean} us each, {longest} us at most")
        });
        *self = Self {
            since: now,
            pictures: 0,
            total: 0,
            longest: 0,
        };
    }
}

/// shortcut: popup widgets, as the list of a `<select>`, are painted apart and not shown. Draw them
/// into the picture when a page needs one (ui.md §3).
unsafe extern "C" fn on_paint(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    kind: cef_paint_element_type_t,
    count: usize,
    changed: *const cef_rect_t,
    buffer: *const c_void,
    width: c_int,
    height: c_int,
) {
    let size = u32::try_from(width).ok().zip(u32::try_from(height).ok());
    if kind == cef_paint_element_type_t::PET_VIEW
        && let Some((width, height)) = size
        && !buffer.is_null()
        && !changed.is_null()
    {
        let started = SystemClock.monotonic_us().0;
        // SAFETY: CEF passes a picture of this size, four bytes a pixel, for the time of the call.
        let bgra = unsafe {
            std::slice::from_raw_parts(buffer.cast::<u8>(), width as usize * height as usize * 4)
        };
        // SAFETY: and as many rectangles as it says.
        let changed = unsafe { std::slice::from_raw_parts(changed, count) };
        let changed: Vec<Rect> = changed
            .iter()
            .map(|it| Rect {
                x: it.x,
                y: it.y,
                width: it.width,
                height: it.height,
            })
            .collect();
        if let Some(pictures) = lock(&PICTURES).as_mut()
            && !pictures.publish(bgra, width, height, &changed)
        {
            requests::trace(|| format!("a picture of {width}x{height} has no place"));
        }
        lock(&PAINTED).add(started, SystemClock.monotonic_us().0);
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}
