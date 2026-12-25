//! Input capture and release hooks (game-adapter.md §15, spike 9).
//!
//! While capture is active, the game's polling of `GetAsyncKeyState`, `GetKeyState`,
//! `GetKeyboardState` and `XInputGetState` returns "up" (zero / neutral), and our own
//! [`poll_real_*`] functions still read the real state through the detour trampolines. Capture is
//! one atomic; neither the detours nor [`capture`]/[`release`] block the game thread.
//!
//! `SIXM_SPIKE_INPUT_DIAG=1` enables the enumeration mode: every distinct caller (API, module and
//! RVA) is logged once, and diagnostic-only detours also watch `RegisterRawInputDevices`,
//! `GetRawInputData` and `GetRawInputBuffer` so the log shows whether the game uses `WM_INPUT`.

pub mod capture;
mod hooked;

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{BOOL, ERROR_DEVICE_NOT_CONNECTED, ERROR_SUCCESS, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardState,
};
use windows_sys::Win32::UI::Input::XboxController::{XINPUT_GAMEPAD, XINPUT_STATE};
use windows_sys::Win32::UI::Input::{
    HRAWINPUT, RAW_INPUT_DATA_COMMAND_FLAGS, RAWINPUT, RAWINPUTDEVICE,
};

use crate::detour;
use crate::error::{Error, Result};
use crate::ffi;

pub use capture::{
    EventProducer, Forwarding, QUEUE_CAPACITY, Subscription, dropped_events, forwarding, producer,
    subscribe,
};
pub use hooked::HookedInput;

/// Environment flag enabling the input API enumeration diagnostic.
pub const INPUT_DIAG_ENV: &str = "SIXM_SPIKE_INPUT_DIAG";
/// Length of the `GetKeyboardState` array, in bytes.
pub const KEYBOARD_STATE_LEN: usize = 256;

const LOG_TARGET: &str = "sixm_host::input";

/// Why capture was released (game-adapter.md §15, ui.md §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseTrigger {
    /// The UI closed or the UI backend disappeared while it held capture.
    UiClose,
    /// A resource stopped while it held focus.
    ResourceStop,
    /// The client lost its connection while UI held capture.
    ConnectionLoss,
    /// The process is shutting down.
    ProcessShutdown,
}

impl ReleaseTrigger {
    /// Every mandatory release trigger.
    pub const ALL: [Self; 4] = [
        Self::UiClose,
        Self::ResourceStop,
        Self::ConnectionLoss,
        Self::ProcessShutdown,
    ];

    /// The name written to the log and docs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UiClose => "ui_close",
            Self::ResourceStop => "resource_stop",
            Self::ConnectionLoss => "connection_loss",
            Self::ProcessShutdown => "process_shutdown",
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::UiClose => 1,
            Self::ResourceStop => 2,
            Self::ConnectionLoss => 3,
            Self::ProcessShutdown => 4,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::UiClose),
            2 => Some(Self::ResourceStop),
            3 => Some(Self::ConnectionLoss),
            4 => Some(Self::ProcessShutdown),
            _ => None,
        }
    }
}

// Bit 0 is the UI sink attachment, bit 1 is active capture and bit 2 is a transient drop guard
// so a new subscriber cannot attach until the old subscriber has finished clearing the queue.
// Bits 3-5 hold the last release trigger, bits 6-37 the UI epoch and bits 38-63 the capture
// generation. One state word keeps subscription drop, capture, release and the trigger record
// from racing into an inconsistent state.
const SINK_ATTACHED_BIT: u64 = 0b001;
const CAPTURED_BIT: u64 = 0b010;
const SINK_CLOSING_BIT: u64 = 0b100;
const FLAGS_MASK: u64 = SINK_ATTACHED_BIT | CAPTURED_BIT | SINK_CLOSING_BIT;
const TRIGGER_SHIFT: u32 = 3;
const TRIGGER_MASK: u64 = 0b111 << TRIGGER_SHIFT;
const UI_EPOCH_SHIFT: u32 = 6;
const UI_EPOCH_MASK: u64 = 0xFFFF_FFFF << UI_EPOCH_SHIFT;
const CAPTURE_GEN_SHIFT: u32 = 38;
const CAPTURE_GEN_MAX: u64 = 0x03FF_FFFF;
const CAPTURE_GEN_MASK: u64 = CAPTURE_GEN_MAX << CAPTURE_GEN_SHIFT;
static STATE: AtomicU64 = AtomicU64::new(0);

fn ui_epoch(state: u64) -> u32 {
    ((state & UI_EPOCH_MASK) >> UI_EPOCH_SHIFT) as u32
}

fn bump_ui_epoch(state: u64) -> u64 {
    let next = ui_epoch(state).wrapping_add(1);
    (state & !UI_EPOCH_MASK) | (u64::from(next) << UI_EPOCH_SHIFT)
}

fn bump_capture_generation(state: u64) -> u64 {
    let next = ((state & CAPTURE_GEN_MASK) >> CAPTURE_GEN_SHIFT).wrapping_add(1) & CAPTURE_GEN_MAX;
    (state & !CAPTURE_GEN_MASK) | (next << CAPTURE_GEN_SHIFT)
}

fn set_trigger(state: u64, trigger: ReleaseTrigger) -> u64 {
    (state & !TRIGGER_MASK) | (u64::from(trigger.code()) << TRIGGER_SHIFT)
}

fn trigger_from_state(state: u64) -> Option<ReleaseTrigger> {
    let code = ((state & TRIGGER_MASK) >> TRIGGER_SHIFT) as u8;
    ReleaseTrigger::from_code(code)
}

fn released_state(state: u64, trigger: ReleaseTrigger) -> u64 {
    set_trigger(bump_capture_generation(state) & !CAPTURED_BIT, trigger)
}

// Trampoline addresses (0 = not installed); written before the detour is enabled and read with
// Acquire by both the hooks and our own `poll_real_*` path.
static ASYNC_KEY_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static KEY_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static KEYBOARD_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static XINPUT_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static XINPUT_DIRECT: AtomicUsize = AtomicUsize::new(0);
static XINPUT_EX_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// A bit for each of the four pads XInput has: whether the game's last read of it, outside a
/// capture, found one.
static PADS: AtomicU8 = AtomicU8::new(0);
static RAW_REGISTER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static RAW_DATA_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static RAW_BUFFER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);

const NEUTRAL_XINPUT_STATE: XINPUT_STATE = XINPUT_STATE {
    dwPacketNumber: 0,
    Gamepad: XINPUT_GAMEPAD {
        wButtons: 0,
        bLeftTrigger: 0,
        bRightTrigger: 0,
        sThumbLX: 0,
        sThumbLY: 0,
        sThumbRX: 0,
        sThumbRY: 0,
    },
};

/// Whether input is currently captured for the UI.
pub fn captured() -> bool {
    STATE.load(Ordering::Acquire) & CAPTURED_BIT != 0
}

/// The trigger that last released an active capture, if any.
pub fn last_release_trigger() -> Option<ReleaseTrigger> {
    trigger_from_state(STATE.load(Ordering::Acquire))
}

/// Whether the input detours were installed by [`install`].
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

/// Take keyboard and mouse input away from the game.
///
/// Requires a subscribed UI sink: a captured input with no UI is the stuck-game fault this spike
/// guards against, so capture is refused instead of letting it happen. Capture is idempotent.
pub fn capture() -> Result<()> {
    loop {
        let state = STATE.load(Ordering::Acquire);
        if state & SINK_ATTACHED_BIT == 0 {
            return Err(Error::Unavailable(
                "input capture requires a subscribed UI sink",
            ));
        }
        if state & CAPTURED_BIT != 0 {
            return Ok(());
        }
        let next = bump_capture_generation(state) | CAPTURED_BIT;
        if STATE
            .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            tracing::info!(target: LOG_TARGET, "input capture acquired");
            return Ok(());
        }
    }
}

/// Give input back to the game and log the trigger.
///
/// Idempotent: releasing when not captured is a no-op that does not overwrite the last trigger.
pub fn release(trigger: ReleaseTrigger) -> Result<()> {
    loop {
        let state = STATE.load(Ordering::Acquire);
        if state & CAPTURED_BIT == 0 {
            return Ok(());
        }
        let next = released_state(state, trigger);
        if STATE
            .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            log_release(trigger);
            return Ok(());
        }
    }
}

fn log_release(trigger: ReleaseTrigger) {
    tracing::info!(target: LOG_TARGET, trigger = trigger.as_str(), "input capture released");
    if diag::enabled() {
        diag::log_summary();
    }
}

/// Clear capture from `DllMain(DLL_PROCESS_DETACH)`.
///
/// Lock-free and allocation-free so it is safe under the loader lock; it cannot log there
/// (observability.md §3.5), so it only records the trigger for diagnostics.
pub fn on_process_detach() {
    loop {
        let state = STATE.load(Ordering::Acquire);
        if state & CAPTURED_BIT == 0 {
            return;
        }
        let next = released_state(state, ReleaseTrigger::ProcessShutdown);
        if STATE
            .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

trait PollSource {
    fn async_key_state(&self, vk: i32) -> i16;
    fn key_state(&self, vk: i32) -> i16;
    fn keyboard_state(&self, out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool;
    fn xinput_state(&self, index: u32, state: *mut XINPUT_STATE) -> u32;
}

struct RealPollSource;

const REAL_SOURCE: RealPollSource = RealPollSource;

impl PollSource for RealPollSource {
    fn async_key_state(&self, vk: i32) -> i16 {
        let address = ASYNC_KEY_TRAMPOLINE.load(Ordering::Acquire);
        if address != 0 {
            // SAFETY: the address is the trampoline created for GetAsyncKeyState's signature.
            let original: unsafe extern "system" fn(i32) -> i16 =
                unsafe { std::mem::transmute(address) };
            // SAFETY: passes the virtual-key code straight to the original function.
            unsafe { original(vk) }
        } else {
            // SAFETY: GetAsyncKeyState has no preconditions.
            unsafe { GetAsyncKeyState(vk) }
        }
    }

    fn key_state(&self, vk: i32) -> i16 {
        let address = KEY_TRAMPOLINE.load(Ordering::Acquire);
        if address != 0 {
            // SAFETY: the address is the trampoline created for GetKeyState's signature.
            let original: unsafe extern "system" fn(i32) -> i16 =
                unsafe { std::mem::transmute(address) };
            // SAFETY: passes the virtual-key code straight to the original function.
            unsafe { original(vk) }
        } else {
            // SAFETY: GetKeyState has no preconditions.
            unsafe { GetKeyState(vk) }
        }
    }

    fn keyboard_state(&self, out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool {
        let address = KEYBOARD_TRAMPOLINE.load(Ordering::Acquire);
        let result = if address != 0 {
            // SAFETY: the address is the trampoline created for GetKeyboardState's signature.
            let original: unsafe extern "system" fn(*mut u8) -> BOOL =
                unsafe { std::mem::transmute(address) };
            // SAFETY: `out` is a valid 256-byte buffer for the call.
            unsafe { original(out.as_mut_ptr()) }
        } else {
            // SAFETY: `out` is a valid 256-byte buffer for the call.
            unsafe { GetKeyboardState(out.as_mut_ptr()) }
        };
        result != 0
    }

    fn xinput_state(&self, index: u32, state: *mut XINPUT_STATE) -> u32 {
        let trampoline = XINPUT_TRAMPOLINE.load(Ordering::Acquire);
        let address = if trampoline != 0 {
            trampoline
        } else {
            XINPUT_DIRECT.load(Ordering::Acquire)
        };
        if address == 0 {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        // SAFETY: the address is the trampoline for XInputGetState or its unpatched export.
        let original: unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32 =
            unsafe { std::mem::transmute(address) };
        // SAFETY: `state` is the caller's output buffer (or null), forwarded unchanged.
        unsafe { original(index, state) }
    }
}

fn game_async_key_state(source: &impl PollSource, vk: i32) -> i16 {
    if captured() {
        0
    } else {
        source.async_key_state(vk)
    }
}

fn game_key_state(source: &impl PollSource, vk: i32) -> i16 {
    if captured() { 0 } else { source.key_state(vk) }
}

fn game_keyboard_state(source: &impl PollSource, out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool {
    if captured() {
        out.fill(0);
        true
    } else {
        source.keyboard_state(out)
    }
}

fn game_xinput_state(source: &impl PollSource, index: u32, state: *mut XINPUT_STATE) -> u32 {
    game_pad_state(index, state, || source.xinput_state(index, state))
}

/// While captured a pad that is there holds still, and one that is not stays absent: the game would
/// else see pads come and go with a page, and ask for a controller or pause.
fn game_pad_state(index: u32, state: *mut XINPUT_STATE, real: impl FnOnce() -> u32) -> u32 {
    let bit = if index < 4 { 1u8 << index } else { 0 };
    if captured() {
        if PADS.load(Ordering::Acquire) & bit == 0 {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        if !state.is_null() {
            // SAFETY: `state` is a non-null output pointer supplied by the caller; write the
            // neutral state without creating a reference to possibly uninitialized memory.
            unsafe { std::ptr::write(state, NEUTRAL_XINPUT_STATE) };
        }
        ERROR_SUCCESS
    } else {
        let answer = real();
        if answer == ERROR_SUCCESS {
            PADS.fetch_or(bit, Ordering::AcqRel);
        } else {
            PADS.fetch_and(!bit, Ordering::AcqRel);
        }
        answer
    }
}

fn real_async_key_state(source: &impl PollSource, vk: i32) -> i16 {
    source.async_key_state(vk)
}

fn real_key_state(source: &impl PollSource, vk: i32) -> i16 {
    source.key_state(vk)
}

fn real_keyboard_state(source: &impl PollSource, out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool {
    source.keyboard_state(out)
}

fn real_xinput_state(source: &impl PollSource, index: u32, state: *mut XINPUT_STATE) -> u32 {
    source.xinput_state(index, state)
}

/// Read the real keyboard state while capture is active.
pub fn poll_real_async_key_state(vk: i32) -> i16 {
    real_async_key_state(&REAL_SOURCE, vk)
}

/// Read the real key state while capture is active.
pub fn poll_real_key_state(vk: i32) -> i16 {
    real_key_state(&REAL_SOURCE, vk)
}

/// Read the real keyboard state array while capture is active.
pub fn poll_real_keyboard_state(out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool {
    real_keyboard_state(&REAL_SOURCE, out)
}

/// Read the real pad state while capture is active.
pub fn poll_real_xinput_state(index: u32, state: &mut XINPUT_STATE) -> u32 {
    real_xinput_state(&REAL_SOURCE, index, std::ptr::from_mut(state))
}

unsafe extern "system" fn hook_get_async_key_state(vk: i32) -> i16 {
    diag::touch(diag::InputApi::GetAsyncKeyState);
    game_async_key_state(&REAL_SOURCE, vk)
}

unsafe extern "system" fn hook_get_key_state(vk: i32) -> i16 {
    diag::touch(diag::InputApi::GetKeyState);
    game_key_state(&REAL_SOURCE, vk)
}

unsafe extern "system" fn hook_get_keyboard_state(state: *mut u8) -> BOOL {
    diag::touch(diag::InputApi::GetKeyboardState);
    if state.is_null() {
        return 0;
    }
    let mut buffer = [0u8; KEYBOARD_STATE_LEN];
    if !game_keyboard_state(&REAL_SOURCE, &mut buffer) {
        return 0;
    }
    // SAFETY: `state` is non-null and, per GetKeyboardState's contract, points to 256 writable
    // bytes for the duration of the call.
    unsafe {
        std::ptr::copy_nonoverlapping(buffer.as_ptr(), state, KEYBOARD_STATE_LEN);
    }
    1
}

unsafe extern "system" fn hook_xinput_get_state(index: u32, state: *mut XINPUT_STATE) -> u32 {
    diag::touch(diag::InputApi::XInputGetState);
    game_xinput_state(&REAL_SOURCE, index, state)
}

/// `XInputGetStateEx`: the same state with the guide button. Kelvaroq reads pads through it when
/// its menu opens by that button.
unsafe extern "system" fn hook_xinput_get_state_ex(index: u32, state: *mut XINPUT_STATE) -> u32 {
    diag::touch(diag::InputApi::XInputGetState);
    // Its buffer ends in a reserved word that XINPUT_STATE lacks: the neutral write leaves it.
    game_pad_state(index, state, || {
        let address = XINPUT_EX_TRAMPOLINE.load(Ordering::Acquire);
        if address == 0 {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        // SAFETY: the address is the trampoline for XInputGetStateEx's signature.
        let original: unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32 =
            unsafe { std::mem::transmute(address) };
        // SAFETY: the caller's arguments, forwarded unchanged.
        unsafe { original(index, state) }
    })
}

unsafe extern "system" fn hook_register_raw_input_devices(
    devices: *const RAWINPUTDEVICE,
    count: u32,
    size: u32,
) -> BOOL {
    diag::touch(diag::InputApi::RegisterRawInputDevices);
    let address = RAW_REGISTER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for RegisterRawInputDevices's signature.
    let original: unsafe extern "system" fn(*const RAWINPUTDEVICE, u32, u32) -> BOOL =
        unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    unsafe { original(devices, count, size) }
}

unsafe extern "system" fn hook_get_raw_input_data(
    hrawinput: HRAWINPUT,
    command: RAW_INPUT_DATA_COMMAND_FLAGS,
    data: *mut c_void,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputData);
    let address = RAW_DATA_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for GetRawInputData's signature.
    let original: unsafe extern "system" fn(
        HRAWINPUT,
        RAW_INPUT_DATA_COMMAND_FLAGS,
        *mut c_void,
        *mut u32,
        u32,
    ) -> u32 = unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    unsafe { original(hrawinput, command, data, size, header_size) }
}

unsafe extern "system" fn hook_get_raw_input_buffer(
    data: *mut RAWINPUT,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputBuffer);
    let address = RAW_BUFFER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for GetRawInputBuffer's signature.
    let original: unsafe extern "system" fn(*mut RAWINPUT, *mut u32, u32) -> u32 =
        unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    unsafe { original(data, size, header_size) }
}

fn export(module: HMODULE, name: &CStr) -> Option<*const ()> {
    // SAFETY: `module` is a live module handle and `name` is a NUL-terminated export name.
    let pointer = unsafe { GetProcAddress(module, name.as_ptr() as *const u8) }?;
    Some(pointer as *const ())
}

/// `XInputGetStateEx` has no name: xinput1_4 exports it as number 100.
fn xinput_ex_export(module: HMODULE) -> Option<*const ()> {
    // SAFETY: `module` is a live module handle; an export is asked by number by passing the number
    // in place of the name.
    let pointer = unsafe { GetProcAddress(module, std::ptr::without_provenance(100)) }?;
    Some(pointer as *const ())
}

fn install_detour(
    api: &'static str,
    target: *const (),
    hook: *const (),
    trampoline: &AtomicUsize,
) -> bool {
    // SAFETY: every call passes a hook declared with the target's exact extern "system" signature.
    match unsafe { detour::install(target, hook, trampoline) } {
        Ok(_) => tracing::info!(target: LOG_TARGET, api, "input detour installed"),
        Err(ref error) => {
            tracing::warn!(target: LOG_TARGET, api, %error, "input detour failed");
            return false;
        }
    }
    true
}

fn install_user32_export(
    api: &'static str,
    user32: HMODULE,
    export_name: &CStr,
    hook: *const (),
    trampoline: &AtomicUsize,
) -> bool {
    let Some(target) = export(user32, export_name) else {
        tracing::warn!(target: LOG_TARGET, api, "input api export not found");
        return false;
    };
    install_detour(api, target, hook, trampoline)
}

fn load_xinput_module() -> HMODULE {
    let name = ffi::wide("xinput1_4.dll");
    // SAFETY: `name` is NUL-terminated; GetModuleHandleW returns 0 when not loaded.
    let module = unsafe { GetModuleHandleW(name.as_ptr()) };
    if module != 0 {
        return module;
    }
    // SAFETY: `name` is NUL-terminated; the module is kept loaded for the detour lifetime.
    unsafe { LoadLibraryW(name.as_ptr()) }
}

fn install_inner() -> Result<()> {
    let diag_enabled = diag::configure_from_env();
    let name = ffi::wide("user32.dll");
    // SAFETY: `name` is NUL-terminated; user32 is always loaded in a GUI process.
    let user32 = unsafe { GetModuleHandleW(name.as_ptr()) };
    if user32 == 0 {
        return Err(Error::Unavailable("user32.dll is not loaded"));
    }

    let mut installed = 0usize;
    if install_user32_export(
        "GetAsyncKeyState",
        user32,
        c"GetAsyncKeyState",
        hook_get_async_key_state as *const (),
        &ASYNC_KEY_TRAMPOLINE,
    ) {
        installed += 1;
    }
    if install_user32_export(
        "GetKeyState",
        user32,
        c"GetKeyState",
        hook_get_key_state as *const (),
        &KEY_TRAMPOLINE,
    ) {
        installed += 1;
    }
    if install_user32_export(
        "GetKeyboardState",
        user32,
        c"GetKeyboardState",
        hook_get_keyboard_state as *const (),
        &KEYBOARD_TRAMPOLINE,
    ) {
        installed += 1;
    }

    let xinput = load_xinput_module();
    if xinput == 0 {
        tracing::warn!(target: LOG_TARGET, api = "XInputGetState", "xinput1_4.dll is unavailable");
    } else if let Some(target) = export(xinput, c"XInputGetState") {
        XINPUT_DIRECT.store(target as usize, Ordering::Release);
        if install_detour(
            "XInputGetState",
            target,
            hook_xinput_get_state as *const (),
            &XINPUT_TRAMPOLINE,
        ) {
            installed += 1;
        }
    } else {
        tracing::warn!(target: LOG_TARGET, api = "XInputGetState", "input api export not found");
    }
    if xinput != 0
        && let Some(target) = xinput_ex_export(xinput)
        && install_detour(
            "XInputGetStateEx",
            target,
            hook_xinput_get_state_ex as *const (),
            &XINPUT_EX_TRAMPOLINE,
        )
    {
        installed += 1;
    }

    if installed == 0 {
        return Err(Error::Unavailable("no input polling detour installed"));
    }
    if diag_enabled {
        install_raw_input_diagnostics(user32);
    }

    tracing::info!(
        target: LOG_TARGET,
        installed,
        diagnostic = diag_enabled,
        "input hooks initialized"
    );
    Ok(())
}

fn install_raw_input_diagnostics(user32: HMODULE) {
    let _ = install_user32_export(
        "RegisterRawInputDevices",
        user32,
        c"RegisterRawInputDevices",
        hook_register_raw_input_devices as *const (),
        &RAW_REGISTER_TRAMPOLINE,
    );
    let _ = install_user32_export(
        "GetRawInputData",
        user32,
        c"GetRawInputData",
        hook_get_raw_input_data as *const (),
        &RAW_DATA_TRAMPOLINE,
    );
    let _ = install_user32_export(
        "GetRawInputBuffer",
        user32,
        c"GetRawInputBuffer",
        hook_get_raw_input_buffer as *const (),
        &RAW_BUFFER_TRAMPOLINE,
    );
}

/// Install the polling detours and, when [`INPUT_DIAG_ENV`] is set, the raw-input diagnostic
/// detours. A second call returns [`Error::Unavailable`] rather than re-patching the process.
pub fn install() -> Result<()> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err(Error::Unavailable("input hooks already installed"));
    }
    let result = install_inner();
    if result.is_err() {
        INSTALLED.store(false, Ordering::SeqCst);
    }
    result
}

mod diag {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW,
    };

    use super::{INPUT_DIAG_ENV, LOG_TARGET, ffi};

    const SEEN_CAPACITY: usize = 256;
    const SEEN_MASK: usize = SEEN_CAPACITY - 1;

    static DIAG_ENABLED: AtomicBool = AtomicBool::new(false);
    static RAW_INPUT_SEEN: AtomicBool = AtomicBool::new(false);

    static SEEN_ASYNC_KEY: SeenSet = SeenSet::new();
    static SEEN_KEY: SeenSet = SeenSet::new();
    static SEEN_KEYBOARD: SeenSet = SeenSet::new();
    static SEEN_XINPUT: SeenSet = SeenSet::new();
    static SEEN_RAW_REGISTER: SeenSet = SeenSet::new();
    static SEEN_RAW_DATA: SeenSet = SeenSet::new();
    static SEEN_RAW_BUFFER: SeenSet = SeenSet::new();

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum InputApi {
        GetAsyncKeyState,
        GetKeyState,
        GetKeyboardState,
        XInputGetState,
        RegisterRawInputDevices,
        GetRawInputData,
        GetRawInputBuffer,
    }

    impl InputApi {
        pub(super) const ALL: [Self; 7] = [
            Self::GetAsyncKeyState,
            Self::GetKeyState,
            Self::GetKeyboardState,
            Self::XInputGetState,
            Self::RegisterRawInputDevices,
            Self::GetRawInputData,
            Self::GetRawInputBuffer,
        ];

        pub(super) const fn name(self) -> &'static str {
            match self {
                Self::GetAsyncKeyState => "GetAsyncKeyState",
                Self::GetKeyState => "GetKeyState",
                Self::GetKeyboardState => "GetKeyboardState",
                Self::XInputGetState => "XInputGetState",
                Self::RegisterRawInputDevices => "RegisterRawInputDevices",
                Self::GetRawInputData => "GetRawInputData",
                Self::GetRawInputBuffer => "GetRawInputBuffer",
            }
        }

        pub(super) const fn is_raw_input(self) -> bool {
            matches!(
                self,
                Self::RegisterRawInputDevices | Self::GetRawInputData | Self::GetRawInputBuffer
            )
        }

        fn seen(self) -> &'static SeenSet {
            match self {
                Self::GetAsyncKeyState => &SEEN_ASYNC_KEY,
                Self::GetKeyState => &SEEN_KEY,
                Self::GetKeyboardState => &SEEN_KEYBOARD,
                Self::XInputGetState => &SEEN_XINPUT,
                Self::RegisterRawInputDevices => &SEEN_RAW_REGISTER,
                Self::GetRawInputData => &SEEN_RAW_DATA,
                Self::GetRawInputBuffer => &SEEN_RAW_BUFFER,
            }
        }
    }

    /// Fixed-size lock-free set of caller addresses, one slot per distinct call site.
    struct SeenSet {
        slots: [AtomicU64; SEEN_CAPACITY],
    }

    impl SeenSet {
        const fn new() -> Self {
            Self {
                slots: [const { AtomicU64::new(0) }; SEEN_CAPACITY],
            }
        }

        /// Insert `address`; returns `true` only for the first insertion of that address.
        fn insert(&self, address: usize) -> bool {
            let key = address as u64;
            if key == 0 {
                return false;
            }
            let start = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & SEEN_MASK;
            let mut slot = start;
            for _ in 0..SEEN_CAPACITY {
                let entry = &self.slots[slot];
                let current = entry.load(Ordering::Relaxed);
                if current == key {
                    return false;
                }
                if current == 0 {
                    match entry.compare_exchange(0, key, Ordering::AcqRel, Ordering::Relaxed) {
                        Ok(_) => return true,
                        Err(existing) if existing == key => return false,
                        Err(_) => {}
                    }
                }
                slot = (slot + 1) & SEEN_MASK;
            }
            false
        }

        fn len(&self) -> usize {
            self.slots
                .iter()
                .filter(|slot| slot.load(Ordering::Relaxed) != 0)
                .count()
        }
    }

    pub(super) fn enabled() -> bool {
        DIAG_ENABLED.load(Ordering::Relaxed)
    }

    pub(super) fn parse_diag_flag(value: &str) -> bool {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes" | "diag"
        )
    }

    pub(super) fn configure_from_env() -> bool {
        let enabled = std::env::var(INPUT_DIAG_ENV)
            .map(|value| parse_diag_flag(&value))
            .unwrap_or(false);
        DIAG_ENABLED.store(enabled, Ordering::Release);
        enabled
    }

    fn module_and_rva(address: usize) -> (String, usize) {
        let mut module: HMODULE = 0;
        // SAFETY: FROM_ADDRESS treats `address` as an address inside a loaded module;
        // UNCHANGED_REFCOUNT avoids touching its reference count; `module` is a valid out pointer.
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                address as *const u16,
                &mut module,
            )
        };
        if ok == 0 || module == 0 {
            return ("<unknown>".to_owned(), address);
        }
        let base = module as usize;
        let path = ffi::module_path(module);
        let file = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(path.as_str())
            .to_owned();
        (file, address.saturating_sub(base))
    }

    /// Record one call of `api`; on the first sighting of a caller site, log its module and RVA.
    ///
    /// `#[inline(never)]` keeps the stack shape `touch <- hook <- caller` so the third frame is
    /// the module that called the hooked API.
    #[inline(never)]
    pub(super) fn touch(api: InputApi) {
        if !DIAG_ENABLED.load(Ordering::Relaxed) {
            return;
        }
        let mut frame: *mut c_void = std::ptr::null_mut();
        // SAFETY: RtlCaptureStackBackTrace writes at most one frame pointer to `frame`.
        let captured = unsafe { RtlCaptureStackBackTrace(2, 1, &mut frame, std::ptr::null_mut()) };
        let address = if captured > 0 { frame as usize } else { 0 };
        if !api.seen().insert(address) {
            return;
        }
        if api.is_raw_input() {
            RAW_INPUT_SEEN.store(true, Ordering::Release);
        }
        let (module, rva) = module_and_rva(address);
        tracing::info!(
            target: LOG_TARGET,
            api = api.name(),
            caller_module = %module,
            caller_rva = format_args!("0x{rva:x}"),
            raw_input = api.is_raw_input(),
            "input api observed"
        );
    }

    pub(super) fn log_summary() {
        if !DIAG_ENABLED.load(Ordering::Relaxed) {
            return;
        }
        let mut apis_seen = 0usize;
        let mut raw_input_sites = 0usize;
        for api in InputApi::ALL {
            let count = api.seen().len();
            apis_seen += count;
            if api.is_raw_input() {
                raw_input_sites += count;
            }
        }
        tracing::info!(
            target: LOG_TARGET,
            apis_seen,
            raw_input_sites,
            raw_input_seen = RAW_INPUT_SEEN.load(Ordering::Acquire),
            "input api enumeration summary"
        );
    }

    #[cfg(test)]
    mod tests {
        use super::{InputApi, SeenSet, module_and_rva, parse_diag_flag};

        #[inline(never)]
        fn anchor() {}

        #[test]
        fn module_and_rva_resolves_the_current_module() {
            let address = anchor as *const () as usize;
            let (module, rva) = module_and_rva(address);
            let expected = std::env::current_exe()
                .ok()
                .and_then(|path| path.file_name().map(|name| name.to_owned()))
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            assert!(
                module.eq_ignore_ascii_case(&expected),
                "module {module:?} should match {expected:?}"
            );
            assert!(rva < 0x1000_0000, "rva {rva:#x} looks like a full address");
            let (unknown, raw) = module_and_rva(0x1234);
            assert_eq!(unknown, "<unknown>");
            assert_eq!(raw, 0x1234);
        }

        #[test]
        fn diag_flag_parser_accepts_the_documented_values() {
            assert!(parse_diag_flag("1"));
            assert!(parse_diag_flag("true"));
            assert!(parse_diag_flag("ON"));
            assert!(parse_diag_flag(" diag "));
            assert!(!parse_diag_flag("0"));
            assert!(!parse_diag_flag(""));
            assert!(!parse_diag_flag("raw"));
        }

        #[test]
        fn seen_set_reports_each_caller_once() {
            let set = SeenSet::new();
            assert_eq!(set.len(), 0);
            assert!(set.insert(0x1234));
            assert!(!set.insert(0x1234));
            assert!(set.insert(0x5678));
            assert_eq!(set.len(), 2);
            assert!(!set.insert(0));
        }

        #[test]
        fn raw_input_apis_are_the_three_raw_input_watchers() {
            let raw: Vec<_> = InputApi::ALL
                .iter()
                .filter(|api| api.is_raw_input())
                .map(|api| api.name())
                .collect();
            assert_eq!(
                raw,
                [
                    "RegisterRawInputDevices",
                    "GetRawInputData",
                    "GetRawInputBuffer"
                ]
            );
        }
    }
}

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicU64, Ordering};

    use sixm_game_api::{InputEvent, Key};
    use windows_sys::Win32::Foundation::{ERROR_DEVICE_NOT_CONNECTED, ERROR_SUCCESS};
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_STATE,
    };

    use super::{
        CAPTURED_BIT, KEYBOARD_STATE_LEN, NEUTRAL_XINPUT_STATE, PollSource, ReleaseTrigger, STATE,
        TEST_LOCK, capture, captured, forwarding, game_async_key_state, game_key_state,
        game_keyboard_state, game_xinput_state, last_release_trigger, on_process_detach, producer,
        real_async_key_state, real_key_state, real_keyboard_state, real_xinput_state, release,
        subscribe,
    };
    use crate::detour;
    use crate::error::Error;
    use crate::input::{Forwarding, QUEUE_CAPACITY, dropped_events};

    static STUB_XINPUT_CALLS: AtomicU64 = AtomicU64::new(0);

    const VK_A: i32 = 0x41;
    const FAKE_PRESSED: i16 = 0xFF80u16 as i16;

    struct FakePollTable {
        keys: [u8; KEYBOARD_STATE_LEN],
        pad_buttons: u16,
        pad_result: u32,
    }

    impl FakePollTable {
        fn new() -> Self {
            Self {
                keys: [0u8; KEYBOARD_STATE_LEN],
                pad_buttons: 0,
                pad_result: ERROR_SUCCESS,
            }
        }

        fn press(&mut self, vk: i32) {
            self.keys[vk as usize] = 0x80;
        }

        fn release_key(&mut self, vk: i32) {
            self.keys[vk as usize] = 0;
        }

        fn set_pad_buttons(&mut self, buttons: u16) {
            self.pad_buttons = buttons;
        }
    }

    impl PollSource for FakePollTable {
        fn async_key_state(&self, vk: i32) -> i16 {
            if self.keys.get(vk as usize).copied().unwrap_or(0) & 0x80 != 0 {
                FAKE_PRESSED
            } else {
                0
            }
        }

        fn key_state(&self, vk: i32) -> i16 {
            self.async_key_state(vk)
        }

        fn keyboard_state(&self, out: &mut [u8; KEYBOARD_STATE_LEN]) -> bool {
            *out = self.keys;
            true
        }

        fn xinput_state(&self, _index: u32, state: *mut XINPUT_STATE) -> u32 {
            if self.pad_result == ERROR_SUCCESS && !state.is_null() {
                // SAFETY: the caller supplied a non-null output pointer for XINPUT_STATE.
                unsafe {
                    state.write(XINPUT_STATE {
                        dwPacketNumber: 1,
                        Gamepad: XINPUT_GAMEPAD {
                            wButtons: self.pad_buttons,
                            bLeftTrigger: 0,
                            bRightTrigger: 0,
                            sThumbLX: 0,
                            sThumbLY: 0,
                            sThumbRX: 0,
                            sThumbRY: 0,
                        },
                    });
                }
            }
            self.pad_result
        }
    }

    fn lock_tests() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn capture_release_round_trip() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");

        let mut fake = FakePollTable::new();
        fake.press(VK_A);
        fake.set_pad_buttons(XINPUT_GAMEPAD_A);

        for round in 0..100 {
            // The game has seen the pad before the capture.
            let mut seen = NEUTRAL_XINPUT_STATE;
            game_xinput_state(&fake, 0, std::ptr::from_mut(&mut seen));
            assert_eq!(
                game_async_key_state(&fake, VK_A),
                FAKE_PRESSED,
                "round {round}"
            );
            assert_eq!(
                real_async_key_state(&fake, VK_A),
                FAKE_PRESSED,
                "round {round}"
            );

            capture().expect("capture");
            assert!(captured(), "round {round}");
            assert_eq!(game_async_key_state(&fake, VK_A), 0, "round {round}");
            assert_eq!(game_key_state(&fake, VK_A), 0, "round {round}");

            let mut keyboard = [0xFFu8; KEYBOARD_STATE_LEN];
            assert!(game_keyboard_state(&fake, &mut keyboard), "round {round}");
            assert!(keyboard.iter().all(|&byte| byte == 0), "round {round}");

            let mut game_pad = NEUTRAL_XINPUT_STATE;
            assert_eq!(
                game_xinput_state(&fake, 0, std::ptr::from_mut(&mut game_pad)),
                ERROR_SUCCESS,
                "round {round}"
            );
            assert_eq!(game_pad.Gamepad.wButtons, 0, "round {round}");

            assert_eq!(
                real_async_key_state(&fake, VK_A),
                FAKE_PRESSED,
                "round {round}"
            );
            assert_eq!(real_key_state(&fake, VK_A), FAKE_PRESSED, "round {round}");
            let mut real_keyboard = [0u8; KEYBOARD_STATE_LEN];
            assert!(
                real_keyboard_state(&fake, &mut real_keyboard),
                "round {round}"
            );
            assert_eq!(real_keyboard[VK_A as usize], 0x80, "round {round}");
            let mut real_pad = NEUTRAL_XINPUT_STATE;
            assert_eq!(
                real_xinput_state(&fake, 0, std::ptr::from_mut(&mut real_pad)),
                ERROR_SUCCESS,
                "round {round}"
            );
            assert_eq!(real_pad.Gamepad.wButtons, XINPUT_GAMEPAD_A, "round {round}");

            release(ReleaseTrigger::UiClose).expect("release");
            assert!(!captured(), "round {round}");
            assert_eq!(
                last_release_trigger(),
                Some(ReleaseTrigger::UiClose),
                "round {round}"
            );

            assert_eq!(
                game_async_key_state(&fake, VK_A),
                FAKE_PRESSED,
                "round {round}"
            );
            let mut restored = [0u8; KEYBOARD_STATE_LEN];
            assert!(game_keyboard_state(&fake, &mut restored), "round {round}");
            assert_eq!(restored[VK_A as usize], 0x80, "round {round}");
            let mut restored_pad = NEUTRAL_XINPUT_STATE;
            assert_eq!(
                game_xinput_state(&fake, 0, std::ptr::from_mut(&mut restored_pad)),
                ERROR_SUCCESS,
                "round {round}"
            );
            assert_eq!(
                restored_pad.Gamepad.wButtons, XINPUT_GAMEPAD_A,
                "round {round}"
            );
        }

        drop(subscription);
    }

    #[test]
    fn release_is_idempotent() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");

        capture().expect("capture");
        assert!(captured());
        release(ReleaseTrigger::UiClose).expect("first release");
        assert!(!captured());
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::UiClose));

        release(ReleaseTrigger::ResourceStop).expect("second release");
        assert!(!captured());
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::UiClose));

        release(ReleaseTrigger::ConnectionLoss).expect("third release");
        assert!(!captured());
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::UiClose));

        release(ReleaseTrigger::ProcessShutdown).expect("fourth release");
        assert!(!captured());

        drop(subscription);
    }

    #[test]
    fn capture_toggles_one_atomic() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let mut fake = FakePollTable::new();
        fake.press(VK_A);
        assert_eq!(game_async_key_state(&fake, VK_A), FAKE_PRESSED);
        STATE.fetch_or(CAPTURED_BIT, Ordering::AcqRel);
        assert_eq!(game_async_key_state(&fake, VK_A), 0);
        STATE.fetch_and(!CAPTURED_BIT, Ordering::AcqRel);
        assert_eq!(game_async_key_state(&fake, VK_A), FAKE_PRESSED);
        drop(subscription);
    }

    #[test]
    fn capture_requires_a_subscribed_ui_sink() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        assert!(!super::capture::sink_attached());
        let error = capture().expect_err("capture without a sink must fail");
        assert!(matches!(error, Error::Unavailable(_)));
        assert!(!captured());
    }

    #[test]
    fn forced_ui_loss_releases_capture_within_one_poll() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let mut fake = FakePollTable::new();
        fake.press(VK_A);

        capture().expect("capture");
        assert!(captured());
        assert_eq!(game_async_key_state(&fake, VK_A), 0);

        drop(subscription);

        assert!(!captured());
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::UiClose));
        assert_eq!(game_async_key_state(&fake, VK_A), FAKE_PRESSED);
    }

    #[test]
    fn process_detach_clears_capture() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");

        capture().expect("capture");
        assert!(captured());
        on_process_detach();
        assert!(!captured());
        assert_eq!(
            last_release_trigger(),
            Some(ReleaseTrigger::ProcessShutdown)
        );

        drop(subscription);
    }

    #[test]
    fn forwarding_decision_tracks_capture_sink_and_queue() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let mut subscription = subscribe().expect("subscribe");
        let producer = producer().expect("producer");

        assert_eq!(forwarding(), Forwarding::Game);
        assert_eq!(
            producer.forward(InputEvent::KeyDown(Key(1))),
            Forwarding::Game
        );

        capture().expect("capture");
        assert_eq!(forwarding(), Forwarding::UiSink);
        for index in 0..QUEUE_CAPACITY as u16 {
            assert_eq!(
                producer.forward(InputEvent::KeyDown(Key(index))),
                Forwarding::UiSink,
                "event {index}"
            );
        }
        let dropped_before = dropped_events();
        assert_eq!(
            producer.forward(InputEvent::KeyDown(Key(QUEUE_CAPACITY as u16))),
            Forwarding::UiSink
        );
        assert_eq!(dropped_events(), dropped_before + 1);

        let mut out = Vec::with_capacity(QUEUE_CAPACITY);
        assert_eq!(subscription.drain(&mut out), QUEUE_CAPACITY);
        // The first one had to go.
        for (code, event) in (1..).zip(&out) {
            assert_eq!(*event, InputEvent::KeyDown(Key(code)));
        }

        release(ReleaseTrigger::UiClose).expect("release");
        assert_eq!(forwarding(), Forwarding::Game);
        drop(subscription);
    }

    #[test]
    fn release_triggers_cover_the_mandatory_paths() {
        assert_eq!(
            ReleaseTrigger::ALL.map(ReleaseTrigger::as_str),
            [
                "ui_close",
                "resource_stop",
                "connection_loss",
                "process_shutdown"
            ]
        );
        assert_eq!(ReleaseTrigger::ALL.len(), 4);
    }

    #[test]
    fn release_records_each_mandatory_trigger() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");

        for trigger in ReleaseTrigger::ALL {
            capture().expect("capture");
            assert!(captured());
            release(trigger).expect("release");
            assert!(!captured());
            assert_eq!(last_release_trigger(), Some(trigger));
        }

        drop(subscription);
    }

    #[test]
    fn release_does_not_replay_swallowed_keys() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let mut subscription = subscribe().expect("subscribe");
        let event_producer = producer().expect("producer");
        let mut fake = FakePollTable::new();

        capture().expect("capture");
        fake.press(VK_A);
        assert_eq!(game_async_key_state(&fake, VK_A), 0);
        assert_eq!(game_key_state(&fake, VK_A), 0);
        let mut keyboard = [0xFFu8; KEYBOARD_STATE_LEN];
        assert!(game_keyboard_state(&fake, &mut keyboard));
        assert_eq!(keyboard[VK_A as usize], 0);
        assert_eq!(
            event_producer.forward(InputEvent::KeyDown(Key(VK_A as u16))),
            Forwarding::UiSink
        );

        fake.release_key(VK_A);
        assert_eq!(game_async_key_state(&fake, VK_A), 0);
        assert_eq!(game_key_state(&fake, VK_A), 0);
        let mut keyboard = [0xFFu8; KEYBOARD_STATE_LEN];
        assert!(game_keyboard_state(&fake, &mut keyboard));
        assert_eq!(keyboard[VK_A as usize], 0);
        assert_eq!(
            event_producer.forward(InputEvent::KeyUp(Key(VK_A as u16))),
            Forwarding::UiSink
        );

        release(ReleaseTrigger::UiClose).expect("release");
        assert_eq!(game_async_key_state(&fake, VK_A), 0);
        assert_eq!(game_key_state(&fake, VK_A), 0);
        let mut keyboard = [0xFFu8; KEYBOARD_STATE_LEN];
        assert!(game_keyboard_state(&fake, &mut keyboard));
        assert_eq!(keyboard[VK_A as usize], 0);
        assert_eq!(
            event_producer.forward(InputEvent::KeyDown(Key(VK_A as u16))),
            Forwarding::Game
        );

        let mut out = Vec::with_capacity(QUEUE_CAPACITY);
        assert_eq!(subscription.drain(&mut out), 2);
        assert_eq!(
            out,
            [
                InputEvent::KeyDown(Key(VK_A as u16)),
                InputEvent::KeyUp(Key(VK_A as u16))
            ]
        );
        drop(event_producer);
        drop(subscription);
    }

    #[test]
    fn stale_release_cannot_overwrite_a_newer_trigger() {
        let _guard = lock_tests();
        let subscription = subscribe().expect("subscribe");

        capture().expect("capture");
        let stale_capture_state = super::STATE.load(Ordering::Acquire);
        release(ReleaseTrigger::ResourceStop).expect("first release");
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::ResourceStop));

        capture().expect("capture");
        release(ReleaseTrigger::ConnectionLoss).expect("second release");
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::ConnectionLoss));
        let stale_next = super::released_state(stale_capture_state, ReleaseTrigger::UiClose);
        assert!(
            super::STATE
                .compare_exchange(
                    stale_capture_state,
                    stale_next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
        );
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::ConnectionLoss));
        drop(subscription);
    }

    #[test]
    fn xinput_error_is_forwarded_when_not_captured() {
        let _guard = lock_tests();
        let mut fake = FakePollTable::new();
        fake.pad_result = ERROR_DEVICE_NOT_CONNECTED;
        let mut state = NEUTRAL_XINPUT_STATE;
        assert_eq!(
            game_xinput_state(&fake, 3, std::ptr::from_mut(&mut state)),
            ERROR_DEVICE_NOT_CONNECTED
        );
    }

    #[test]
    fn captured_xinput_writes_neutral_state_to_uninitialized_output() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let fake = FakePollTable::new();
        let mut seen = NEUTRAL_XINPUT_STATE;
        game_xinput_state(&fake, 0, std::ptr::from_mut(&mut seen));
        capture().expect("capture");

        let mut state = MaybeUninit::<XINPUT_STATE>::uninit();
        assert_eq!(
            game_xinput_state(&fake, 0, state.as_mut_ptr()),
            ERROR_SUCCESS
        );
        // SAFETY: the captured path wrote the whole neutral state through the out pointer.
        let state = unsafe { state.assume_init() };
        assert_eq!(state.dwPacketNumber, NEUTRAL_XINPUT_STATE.dwPacketNumber);
        assert_eq!(state.Gamepad.wButtons, 0);
        assert_eq!(
            game_xinput_state(&fake, 0, std::ptr::null_mut()),
            ERROR_SUCCESS
        );

        release(ReleaseTrigger::UiClose).expect("release");
        drop(subscription);
    }

    #[test]
    fn while_captured_a_pad_is_there_only_if_it_was() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let mut there = FakePollTable::new();
        let mut gone = FakePollTable::new();
        gone.pad_result = ERROR_DEVICE_NOT_CONNECTED;
        let mut state = NEUTRAL_XINPUT_STATE;
        let mut read = |source: &FakePollTable, index| {
            game_xinput_state(source, index, std::ptr::from_mut(&mut state))
        };

        // Pad 1 stays, pad 2 is pulled out before the capture, and there is no fifth slot.
        for index in [1, 2, 4] {
            read(&there, index);
        }
        read(&gone, 2);
        capture().expect("capture");
        // The source is not asked: what it would say now does not matter.
        there.pad_result = ERROR_DEVICE_NOT_CONNECTED;
        gone.pad_result = ERROR_SUCCESS;
        assert_eq!(read(&there, 1), ERROR_SUCCESS);
        for index in [2, 3, 4, u32::MAX] {
            assert_eq!(read(&gone, index), ERROR_DEVICE_NOT_CONNECTED, "{index}");
        }

        release(ReleaseTrigger::UiClose).expect("release");
        drop(subscription);
    }

    #[test]
    fn event_producer_is_single_owner() {
        let _guard = lock_tests();
        let first = producer().expect("first producer");
        let error = match producer() {
            Ok(_) => panic!("second producer must be refused"),
            Err(error) => error,
        };
        assert!(matches!(error, Error::Unavailable(_)));
        drop(first);
        let second = producer().expect("producer after drop");
        drop(second);
    }

    #[test]
    fn dropping_subscription_discards_queued_events() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        capture().expect("capture");
        let event_producer = producer().expect("producer");
        assert_eq!(
            event_producer.forward(InputEvent::KeyDown(Key(7))),
            Forwarding::UiSink
        );
        drop(event_producer);
        drop(subscription);

        let mut next = subscribe().expect("resubscribe");
        let mut out = Vec::with_capacity(QUEUE_CAPACITY);
        assert_eq!(next.drain(&mut out), 0);
        drop(next);
    }

    #[test]
    fn subscription_drop_racing_with_capture_never_leaves_capture_set() {
        let _guard = lock_tests();
        for round in 0..64 {
            let _ = release(ReleaseTrigger::UiClose);
            let subscription = subscribe().expect("subscribe");
            let worker = std::thread::spawn(|| {
                for _ in 0..256 {
                    let _ = capture();
                }
            });
            std::thread::yield_now();
            drop(subscription);
            worker.join().expect("capture thread");
            assert!(!captured(), "round {round}");
            assert!(!super::capture::sink_attached(), "round {round}");
        }
    }

    #[inline(never)]
    extern "system" fn xinput_stub(index: u32, state: *mut XINPUT_STATE) -> u32 {
        let index = std::hint::black_box(index);
        STUB_XINPUT_CALLS.fetch_add(1, Ordering::Relaxed);
        if !state.is_null() {
            // SAFETY: the caller supplied a non-null output pointer for XINPUT_STATE.
            unsafe {
                state.write(XINPUT_STATE {
                    dwPacketNumber: index,
                    Gamepad: XINPUT_GAMEPAD {
                        wButtons: XINPUT_GAMEPAD_A,
                        bLeftTrigger: 0,
                        bRightTrigger: 0,
                        sThumbLX: 0,
                        sThumbLY: 0,
                        sThumbRX: 0,
                        sThumbRY: 0,
                    },
                });
            }
        }
        ERROR_SUCCESS
    }

    #[test]
    fn xinput_hook_trampoline_bypasses_original_when_captured() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let previous_trampoline = super::XINPUT_TRAMPOLINE.load(Ordering::Acquire);
        // SAFETY: `xinput_stub` and `hook_xinput_get_state` share the exact extern "system"
        // signature.
        let detour = unsafe {
            detour::install(
                xinput_stub as *const (),
                super::hook_xinput_get_state as *const (),
                &super::XINPUT_TRAMPOLINE,
            )
        }
        .expect("a function");

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let before = STUB_XINPUT_CALLS.load(Ordering::Relaxed);
            let mut state = MaybeUninit::<XINPUT_STATE>::uninit();
            assert_eq!(xinput_stub(2, state.as_mut_ptr()), ERROR_SUCCESS);
            // SAFETY: the stub initialized the full output state through the pointer.
            let state = unsafe { state.assume_init() };
            assert_eq!(state.dwPacketNumber, 2);
            assert_eq!(state.Gamepad.wButtons, XINPUT_GAMEPAD_A);
            assert_eq!(STUB_XINPUT_CALLS.load(Ordering::Relaxed), before + 1);

            capture().expect("capture");
            let mut captured_state = MaybeUninit::<XINPUT_STATE>::uninit();
            assert_eq!(xinput_stub(2, captured_state.as_mut_ptr()), ERROR_SUCCESS);
            // SAFETY: the captured hook wrote the neutral state through the output pointer.
            let captured_state = unsafe { captured_state.assume_init() };
            assert_eq!(captured_state.dwPacketNumber, 0);
            assert_eq!(captured_state.Gamepad.wButtons, 0);
            assert_eq!(
                STUB_XINPUT_CALLS.load(Ordering::Relaxed),
                before + 1,
                "captured hook must not call the original"
            );
            assert_eq!(xinput_stub(2, std::ptr::null_mut()), ERROR_SUCCESS);
            assert_eq!(
                STUB_XINPUT_CALLS.load(Ordering::Relaxed),
                before + 1,
                "captured null output must not call the original"
            );

            release(ReleaseTrigger::UiClose).expect("release");
            assert_eq!(xinput_stub(2, std::ptr::null_mut()), ERROR_SUCCESS);
            assert_eq!(
                STUB_XINPUT_CALLS.load(Ordering::Relaxed),
                before + 2,
                "released hook must forward null to the original"
            );
        }));

        // SAFETY: no thread is executing the hook or trampoline; this test calls it synchronously
        // on the current thread only.
        let removed = unsafe { detour::remove(detour) };
        super::XINPUT_TRAMPOLINE.store(previous_trampoline, Ordering::Release);
        drop(subscription);
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
        removed.expect("installed");
    }

    #[test]
    fn captured_input_answers_neutral_for_the_pad_state_read_by_number() {
        let _guard = lock_tests();
        let _ = release(ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let module = super::load_xinput_module();
        assert_ne!(module, 0, "xinput1_4.dll");
        let target = super::xinput_ex_export(module).expect("export 100 of xinput1_4.dll");
        // SAFETY: the export and `hook_xinput_get_state_ex` have the signature of
        // XInputGetStateEx.
        let detour = unsafe {
            detour::install(
                target,
                super::hook_xinput_get_state_ex as *const (),
                &super::XINPUT_EX_TRAMPOLINE,
            )
        }
        .expect("a function");
        // SAFETY: the same signature.
        let read: unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32 =
            unsafe { std::mem::transmute(target) };

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The buffer is longer than XINPUT_STATE, as the one of XInputGetStateEx is.
            let mut state = [NEUTRAL_XINPUT_STATE; 2];
            state[0].Gamepad.wButtons = XINPUT_GAMEPAD_A;
            // A stand-in for the game's last read: a pad in the first slot, none in the second.
            super::game_pad_state(0, std::ptr::null_mut(), || ERROR_SUCCESS);
            super::game_pad_state(1, std::ptr::null_mut(), || ERROR_DEVICE_NOT_CONNECTED);
            capture().expect("capture");
            // SAFETY: the buffer holds more than the function writes.
            assert_eq!(unsafe { read(0, state.as_mut_ptr()) }, ERROR_SUCCESS);
            assert_eq!(state[0].Gamepad.wButtons, 0);
            for index in [1, 4] {
                // SAFETY: the same buffer.
                let answer = unsafe { read(index, state.as_mut_ptr()) };
                assert_eq!(answer, ERROR_DEVICE_NOT_CONNECTED, "{index}");
            }
            release(ReleaseTrigger::UiClose).expect("release");
            // There is no fifth pad, so the real function never answers success for it.
            // SAFETY: the same buffer.
            assert_ne!(unsafe { read(4, state.as_mut_ptr()) }, ERROR_SUCCESS);
        }));

        // SAFETY: only this thread has called the export since the detour went in.
        let removed = unsafe { detour::remove(detour) };
        super::XINPUT_EX_TRAMPOLINE.store(0, Ordering::Release);
        drop(subscription);
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
        removed.expect("installed");
    }
}
