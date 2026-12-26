//! The part of PengVIn's mod interface that SixM uses, from its MIT crate `pengvin-mod` and
//! `pengvin_mod.h` (ABI 1.8), Copyright (c) 2026 PengVIn contributors. The license is in
//! `licenses/other/pengvin-mod.txt`. A table we do not use is room of its size.

use std::ffi::c_char;

/// Borrowed UTF-8, without a NUL at its end.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Utf8 {
    pub data: *const u8,
    pub len: usize,
}

impl Utf8 {
    pub fn new(text: &str) -> Self {
        Self {
            data: text.as_ptr(),
            len: text.len(),
        }
    }

    /// The text, with a replacement for what is not UTF-8.
    ///
    /// # Safety
    /// `data` must be readable for `len` bytes, or null.
    pub unsafe fn text(self) -> String {
        if self.data.is_null() {
            return String::new();
        }
        // SAFETY: the caller vouches for the bytes.
        let bytes = unsafe { std::slice::from_raw_parts(self.data, self.len) };
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// `pengvin_host_api_t`, up to the last field we read. A newer PengVIn has a longer one.
#[repr(C)]
pub struct HostApi {
    pub abi_version: u32,
    /// Size of the whole table of this PengVIn.
    pub size: u32,
    pub title_base: usize,
    pub title_image_size: u32,
    pub title_timestamp: u32,
    pub mod_id: Utf8,
    pub data_dir: Utf8,
    pub ctx: usize,
    pub log: unsafe extern "C" fn(ctx: usize, level: u8, message: Utf8),
    /// `toast`, `actions`, `config` and `natives`.
    pub unused_before_memory: [usize; 22],
    pub memory: MemoryApi,
    /// `hooks`, `input`, `audio`, `events` and `world`.
    pub unused_after_memory: [usize; 50],
    /// The folder of the mod.
    pub mod_dir: Utf8,
    /// What lies between, ABI 1.1 to 1.3 and the screens of 1.4.
    pub unused_before_programs: [usize; 60],
    /// ABI 1.4.
    pub programs: ProgramsApi,
}

/// `pengvin_programs_api_t`: programs that PengVIn starts for a mod. They end by themselves.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProgramsApi {
    pub ctx: usize,
    /// 0, or an errno.
    pub run: unsafe extern "C" fn(
        ctx: usize,
        run: *const ProgramRun,
        started: *mut ProgramStarted,
    ) -> i32,
}

/// `pengvin_program_run_t`.
#[repr(C)]
pub struct ProgramRun {
    pub size: u32,
    pub argc: u32,
    /// The program, then its arguments.
    pub argv: *const *const c_char,
    /// The program's input, lent for the call, or -1.
    pub input: i32,
    /// Outputs past its errors.
    pub extra: u32,
    /// [`PROGRAM_NETWORK`], or 0.
    pub flags: u32,
}

/// `pengvin_program_started_t`. The descriptors are the caller's to close.
#[repr(C)]
pub struct ProgramStarted {
    /// Set by the caller.
    pub size: u32,
    pub pid: u32,
    pub output: i32,
    pub errors: i32,
    pub extra: [i32; 8],
}

/// The program is not cut off from the network, as the game is. Only for a mod whose `mod.toml` says
/// `network = true`.
pub const PROGRAM_NETWORK: u32 = 1;

/// `pengvin_memory_api_t`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryApi {
    pub read: unsafe extern "C" fn(at: usize, out: *mut u8, len: usize) -> bool,
    pub write: unsafe extern "C" fn(at: usize, data: *const u8, len: usize) -> bool,
    pub is_readable: extern "C" fn(at: usize, len: usize) -> bool,
    /// `find_pattern` and `call_win64`. The latter goes on after a fault, which we never do
    /// (ADR-0020), so the calls into the game are our own.
    pub unused: [usize; 2],
    /// Address of the thread local storage block of the game on this thread, or 0 on a thread that
    /// is none of the game's.
    pub title_tls_block: extern "C" fn() -> usize,
    /// The number the game has for this thread.
    pub win32_tid: extern "C" fn() -> u32,
}

/// `pengvin_mod_callbacks_t`. PengVIn gives it with `size` set and no callbacks.
#[repr(C)]
pub struct ModCallbacks {
    pub size: u32,
    pub user: usize,
    pub tick: Option<unsafe extern "C" fn(user: usize, frame: u32, dt: f64, player_ready: bool)>,
    pub overlay: Option<unsafe extern "C" fn(user: usize, surface: *const ())>,
    pub on_key: Option<
        unsafe extern "C" fn(user: usize, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool,
    >,
    pub on_mouse: Option<
        unsafe extern "C" fn(user: usize, buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool,
    >,
    pub on_gamepad:
        Option<unsafe extern "C" fn(user: usize, slot: u32, connected: bool, pad: *mut ()) -> u32>,
    pub shutdown: Option<unsafe extern "C" fn(user: usize)>,
}

/// The major version of the interface, which both sides check.
pub const ABI_VERSION: u32 = 1;
/// `pengvin_log_level_t`.
pub const LOG_ERROR: u8 = 0;
pub const LOG_INFO: u8 = 2;

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    /// The numbers a C compiler gives for `pengvin_mod.h` of ABI 1.8.
    #[test]
    fn the_tables_are_those_of_the_header() {
        assert_eq!(size_of::<Utf8>(), 16);
        assert_eq!(
            (
                offset_of!(HostApi, abi_version),
                offset_of!(HostApi, size),
                offset_of!(HostApi, title_base),
                offset_of!(HostApi, title_image_size),
                offset_of!(HostApi, title_timestamp),
                offset_of!(HostApi, mod_id),
                offset_of!(HostApi, data_dir),
                offset_of!(HostApi, ctx),
                offset_of!(HostApi, log),
                offset_of!(HostApi, memory),
            ),
            (0, 4, 8, 16, 20, 24, 40, 56, 64, 248)
        );
        assert_eq!(
            (
                offset_of!(HostApi, mod_dir),
                offset_of!(HostApi, programs),
                size_of::<HostApi>(),
            ),
            (704, 1200, 1216)
        );
        assert_eq!(
            (
                size_of::<ProgramsApi>(),
                size_of::<ProgramRun>(),
                offset_of!(ProgramRun, argv),
                offset_of!(ProgramRun, input),
                offset_of!(ProgramRun, flags),
                size_of::<ProgramStarted>(),
                offset_of!(ProgramStarted, output),
                offset_of!(ProgramStarted, extra),
            ),
            (16, 32, 8, 16, 24, 48, 8, 16)
        );
        assert_eq!(
            (
                size_of::<MemoryApi>(),
                offset_of!(MemoryApi, is_readable),
                offset_of!(MemoryApi, title_tls_block),
                offset_of!(MemoryApi, win32_tid),
            ),
            (56, 16, 40, 48)
        );
        assert_eq!(
            (
                size_of::<ModCallbacks>(),
                offset_of!(ModCallbacks, user),
                offset_of!(ModCallbacks, tick),
                offset_of!(ModCallbacks, shutdown),
            ),
            (64, 8, 16, 56)
        );
    }
}
