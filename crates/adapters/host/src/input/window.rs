//! What reaches the game past the polls, held back while a page has the input (game-adapter.md §15):
//! raw input, the messages of the game's window, and the system's pointer, which the layers lock to
//! the middle of the window and put back there. A release always gets through, or a key or button
//! would stay down in the game.
//!
//! What is held back from the window's messages goes to the UI from there.
//!
//! While nothing is captured each detour reads one atomic and calls the original. No detour takes a
//! lock, allocates or logs.

use std::ffi::c_void;
use std::ptr::{addr_of, addr_of_mut};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use sixm_game_api::{InputEvent, Key, MouseButton};

use windows_sys::Win32::Foundation::{BOOL, HMODULE, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::{
    HRAWINPUT, RAW_INPUT_DATA_COMMAND_FLAGS, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD,
    RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, MSG, SetCursorPos,
    WHEEL_DELTA, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    RI_KEY_BREAK, RI_MOUSE_BUTTON_1_UP, RI_MOUSE_BUTTON_2_UP, RI_MOUSE_BUTTON_3_UP,
    RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_UP, WM_NULL,
};

use super::capture::forward_from_window;
use super::{ReleaseTrigger, captured, diag, install_user32_export, release};

/// `MOUSE_MOVE_ABSOLUTE`: the two numbers of a movement are a place, not a distance.
const MOUSE_MOVE_ABSOLUTE: u16 = 1;
const BUTTONS_UP: u32 = RI_MOUSE_BUTTON_1_UP
    | RI_MOUSE_BUTTON_2_UP
    | RI_MOUSE_BUTTON_3_UP
    | RI_MOUSE_BUTTON_4_UP
    | RI_MOUSE_BUTTON_5_UP;
/// A virtual key that no keyboard has.
const NO_KEY: u16 = 0xFF;

static DATA_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static BUFFER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static DISPATCH_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static CLIP_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static SET_POINTER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static GET_POINTER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// Where the game is told its pointer is while captured: see [`pack`].
static HELD: AtomicU64 = AtomicU64::new(0);
/// The window the game is shown in, 0 until a swap chain tells.
static GAME_WINDOW: AtomicUsize = AtomicUsize::new(0);
/// Where the system's pointer was in it at the last movement, [`NOWHERE`] before the first.
static LAST_MOVE: AtomicU64 = AtomicU64::new(NOWHERE);
/// No place: the two numbers of a movement message are 16 bits each.
const NOWHERE: u64 = u64::MAX;

/// Tells which window the game is shown in: the one of its swap chain.
pub(crate) fn set_game_window(window: usize) {
    GAME_WINDOW.store(window, Ordering::Release);
}

/// Gives the input back when the player is no longer in the game's window. For the present hook,
/// once a frame: the messages that tell of a lost focus are sent, not dispatched.
pub(crate) fn watch_focus() {
    if captured() {
        focus_seen(has_focus());
    }
}

fn focus_seen(has_focus: bool) {
    if !has_focus {
        let _ = release(ReleaseTrigger::FocusLost);
    }
}

fn has_focus() -> bool {
    let game = GAME_WINDOW.load(Ordering::Acquire) as isize;
    // SAFETY: two queries that take any value of a window.
    game != 0 && unsafe { GetForegroundWindow() == GetAncestor(game, GA_ROOT) }
}

/// One word for both, so that nothing reads half of each. A screen left of or above the first one
/// has negative places.
fn pack(x: i32, y: i32) -> u64 {
    u64::from(x.cast_unsigned()) | u64::from(y.cast_unsigned()) << 32
}

fn unpack(at: u64) -> (i32, i32) {
    ((at as u32).cast_signed(), ((at >> 32) as u32).cast_signed())
}

/// Forgets what belongs to the last capture and holds the pointer where it is. Before the next
/// capture is taken, so that nothing reads an empty place.
pub(super) fn begin() {
    LAST_MOVE.store(NOWHERE, Ordering::Release);
    let mut at = POINT { x: 0, y: 0 };
    let address = GET_POINTER_TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline for GetCursorPos's signature, or the function itself, with a place to
    // write to.
    let read = unsafe {
        if address == 0 {
            GetCursorPos(&mut at)
        } else {
            let original: unsafe extern "system" fn(*mut POINT) -> BOOL =
                std::mem::transmute(address);
            original(&mut at)
        }
    };
    if read != 0 {
        HELD.store(pack(at.x, at.y), Ordering::Release);
    }
}

/// Lets the pointer out of the layer's lock, so that it moves over a page. After the capture is
/// taken, so that the layer cannot lock it again.
pub(super) fn unclip() {
    let address = CLIP_TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline for ClipCursor's signature, or the function itself; null unclips.
    unsafe {
        if address == 0 {
            ClipCursor(std::ptr::null());
        } else {
            let original: unsafe extern "system" fn(*const RECT) -> BOOL =
                std::mem::transmute(address);
            original(std::ptr::null());
        }
    }
}

/// Puts the pointer back where the game was told it is. Before a capture ends: the layer reads its
/// movement from the place it left the pointer at, and would else see the whole way over the page.
/// Not when the player is in another program.
pub(super) fn restore_pointer() {
    restore(has_focus());
}

fn restore(has_focus: bool) {
    if !has_focus {
        return;
    }
    let (x, y) = unpack(HELD.load(Ordering::Acquire));
    let address = SET_POINTER_TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline for SetCursorPos's signature, or the function itself.
    unsafe {
        if address == 0 {
            SetCursorPos(x, y);
        } else {
            let original: unsafe extern "system" fn(i32, i32) -> BOOL =
                std::mem::transmute(address);
            original(x, y);
        }
    }
}

/// Whether the game must not get this message of its window. Releases, the system keys (Alt+F4,
/// Alt+Tab), focus, size, close and raw input, which must be cleaned up, are not among them.
fn is_held(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDOWN
            | WM_RBUTTONDBLCLK
            | WM_MBUTTONDOWN
            | WM_MBUTTONDBLCLK
            | WM_XBUTTONDOWN
            | WM_XBUTTONDBLCLK
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_KEYDOWN
            | WM_CHAR
    )
}

/// What a button, wheel or key message is for the UI. Movement is apart: it needs the last place.
fn event_of(message: u32, wparam: WPARAM) -> Option<InputEvent> {
    use InputEvent::{KeyDown, KeyUp, MouseButtonDown, MouseButtonUp, MouseWheel};
    let high = (wparam >> 16) as u16;
    let side = if high == 1 {
        MouseButton::Back
    } else {
        MouseButton::Forward
    };
    Some(match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => MouseButtonDown(MouseButton::Left),
        WM_LBUTTONUP => MouseButtonUp(MouseButton::Left),
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => MouseButtonDown(MouseButton::Right),
        WM_RBUTTONUP => MouseButtonUp(MouseButton::Right),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => MouseButtonDown(MouseButton::Middle),
        WM_MBUTTONUP => MouseButtonUp(MouseButton::Middle),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => MouseButtonDown(side),
        WM_XBUTTONUP => MouseButtonUp(side),
        // shortcut: parts of a notch, which touchpads send, are lost; sum them when one is missed.
        WM_MOUSEWHEEL => MouseWheel {
            delta: i32::from(high.cast_signed()) / WHEEL_DELTA as i32,
        },
        WM_KEYDOWN => KeyDown(Key(wparam as u16)),
        WM_KEYUP => KeyUp(Key(wparam as u16)),
        _ => return None,
    })
}

/// How far the system's pointer went since the last movement message, to the place in `lparam`.
fn movement(lparam: LPARAM) -> Option<InputEvent> {
    let place = |at: u64| {
        let part = |bits: u64| i32::from((bits as u16).cast_signed());
        (part(at), part(at >> 16))
    };
    let now = lparam as u64 & 0xFFFF_FFFF;
    let last = LAST_MOVE.swap(now, Ordering::AcqRel);
    if last == NOWHERE || last == now {
        return None;
    }
    let ((x, y), (from_x, from_y)) = (place(now), place(last));
    Some(InputEvent::MouseMove {
        dx: x - from_x,
        dy: y - from_y,
    })
}

unsafe extern "system" fn hook_dispatch_message(message: *const MSG) -> LRESULT {
    let address = DISPATCH_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for DispatchMessageW's signature.
    let original: unsafe extern "system" fn(*const MSG) -> LRESULT =
        unsafe { std::mem::transmute(address) };
    if captured() && !message.is_null() {
        // SAFETY: the caller's message, only read.
        let it = unsafe { &*message };
        // Only the game's window: a message box of a layer stays usable.
        if it.hwnd != 0 && it.hwnd as usize == GAME_WINDOW.load(Ordering::Acquire) {
            let event = match it.message {
                WM_MOUSEMOVE => movement(it.lParam),
                other => event_of(other, it.wParam),
            };
            if let Some(event) = event {
                forward_from_window(event);
            }
            if is_held(it.message) {
                return 0;
            }
        }
    }
    // SAFETY: the caller's argument, forwarded unchanged.
    unsafe { original(message) }
}

/// Takes out of a raw input record what the game must not see: movement, wheel and presses. Records
/// of other devices stay as they are.
///
/// # Safety
/// `record` points to a whole record of the kind its header names. It need not be aligned.
unsafe fn hold_raw(record: *mut RAWINPUT) {
    // SAFETY: the header is at the front of every record.
    let kind = unsafe { addr_of!((*record).header.dwType).read_unaligned() };
    if kind == RIM_TYPEMOUSE {
        // SAFETY: a mouse record holds a whole RAWMOUSE, and no reference to it is made.
        unsafe {
            let at = addr_of_mut!((*record).data.mouse);
            let mut mouse = at.read_unaligned();
            // Zero as a distance moves nothing. Zero as a place would move to the corner.
            mouse.usFlags &= !MOUSE_MOVE_ABSOLUTE;
            (mouse.lLastX, mouse.lLastY, mouse.ulRawButtons) = (0, 0, 0);
            mouse.Anonymous.Anonymous.usButtonFlags &= BUTTONS_UP as u16;
            mouse.Anonymous.Anonymous.usButtonData = 0;
            at.write_unaligned(mouse);
        }
    } else if kind == RIM_TYPEKEYBOARD {
        // SAFETY: a keyboard record holds a whole RAWKEYBOARD, and no reference to it is made.
        unsafe {
            let at = addr_of_mut!((*record).data.keyboard);
            let mut key = at.read_unaligned();
            if u32::from(key.Flags) & RI_KEY_BREAK == 0 {
                (key.MakeCode, key.VKey, key.Message) = (0, NO_KEY, WM_NULL);
                at.write_unaligned(key);
            }
        }
    }
}

/// [`hold_raw`] on the records of a `GetRawInputBuffer` read, which follow each other on borders of
/// eight bytes.
///
/// # Safety
/// `first` points to `count` whole records, as `GetRawInputBuffer` writes them.
unsafe fn hold_raw_buffer(first: *mut RAWINPUT, count: u32) {
    let mut at = first.cast::<u8>();
    for _ in 0..count {
        let record = at.cast::<RAWINPUT>();
        // SAFETY: the caller promises a whole record here.
        let size = unsafe {
            hold_raw(record);
            addr_of!((*record).header.dwSize).read_unaligned()
        } as usize;
        let step = (at as usize + size).next_multiple_of(8) - at as usize;
        at = at.wrapping_add(step);
    }
}

unsafe extern "system" fn hook_get_raw_input_data(
    input: HRAWINPUT,
    command: RAW_INPUT_DATA_COMMAND_FLAGS,
    data: *mut c_void,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputData);
    let address = DATA_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return u32::MAX;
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
    let read = unsafe { original(input, command, data, size, header_size) };
    // Only a record that was read: size queries, the header alone and errors stay.
    if captured()
        && command == RID_INPUT
        && !data.is_null()
        && read != u32::MAX
        && read as usize >= size_of::<RAWINPUTHEADER>()
    {
        // SAFETY: the original wrote the whole record into `data`.
        unsafe { hold_raw(data.cast()) };
    }
    read
}

unsafe extern "system" fn hook_get_raw_input_buffer(
    data: *mut RAWINPUT,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputBuffer);
    let address = BUFFER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return u32::MAX;
    }
    // SAFETY: the address is the trampoline for GetRawInputBuffer's signature.
    let original: unsafe extern "system" fn(*mut RAWINPUT, *mut u32, u32) -> u32 =
        unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    let count = unsafe { original(data, size, header_size) };
    if captured() && !data.is_null() && count != u32::MAX {
        // SAFETY: the original wrote `count` records into `data`.
        unsafe { hold_raw_buffer(data, count) };
    }
    count
}

unsafe extern "system" fn hook_clip_cursor(rect: *const RECT) -> BOOL {
    // A lock is answered and not done. Unlocking always passes.
    if captured() && !rect.is_null() {
        return 1;
    }
    let address = CLIP_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for ClipCursor's signature.
    let original: unsafe extern "system" fn(*const RECT) -> BOOL =
        unsafe { std::mem::transmute(address) };
    // SAFETY: the caller's argument, forwarded unchanged.
    unsafe { original(rect) }
}

unsafe extern "system" fn hook_set_cursor_pos(x: i32, y: i32) -> BOOL {
    if captured() {
        HELD.store(pack(x, y), Ordering::Release);
        return 1;
    }
    let address = SET_POINTER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for SetCursorPos's signature.
    let original: unsafe extern "system" fn(i32, i32) -> BOOL =
        unsafe { std::mem::transmute(address) };
    // SAFETY: the caller's arguments, forwarded unchanged.
    unsafe { original(x, y) }
}

unsafe extern "system" fn hook_get_cursor_pos(point: *mut POINT) -> BOOL {
    if captured() && !point.is_null() {
        let (x, y) = unpack(HELD.load(Ordering::Acquire));
        // SAFETY: the caller's place for the answer.
        unsafe { point.write(POINT { x, y }) };
        return 1;
    }
    let address = GET_POINTER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline for GetCursorPos's signature.
    let original: unsafe extern "system" fn(*mut POINT) -> BOOL =
        unsafe { std::mem::transmute(address) };
    // SAFETY: the caller's argument, forwarded unchanged.
    unsafe { original(point) }
}

/// Puts the detours in. Whether all of them are.
pub(super) fn install(user32: HMODULE) -> bool {
    let data = install_user32_export(
        "GetRawInputData",
        user32,
        c"GetRawInputData",
        hook_get_raw_input_data as *const (),
        &DATA_TRAMPOLINE,
    );
    let buffer = install_user32_export(
        "GetRawInputBuffer",
        user32,
        c"GetRawInputBuffer",
        hook_get_raw_input_buffer as *const (),
        &BUFFER_TRAMPOLINE,
    );
    let dispatch = install_user32_export(
        "DispatchMessageW",
        user32,
        c"DispatchMessageW",
        hook_dispatch_message as *const (),
        &DISPATCH_TRAMPOLINE,
    );
    let clip = install_user32_export(
        "ClipCursor",
        user32,
        c"ClipCursor",
        hook_clip_cursor as *const (),
        &CLIP_TRAMPOLINE,
    );
    let set = install_user32_export(
        "SetCursorPos",
        user32,
        c"SetCursorPos",
        hook_set_cursor_pos as *const (),
        &SET_POINTER_TRAMPOLINE,
    );
    let get = install_user32_export(
        "GetCursorPos",
        user32,
        c"GetCursorPos",
        hook_get_cursor_pos as *const (),
        &GET_POINTER_TRAMPOLINE,
    );
    data && buffer && dispatch && clip && set && get
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, PoisonError};
    use windows_sys::Win32::UI::Input::{
        GetRawInputBuffer, GetRawInputData, RAWKEYBOARD, RAWMOUSE, RIM_TYPEHID,
    };

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_WNDPROC,
        GetClipCursor, RI_MOUSE_BUTTON_1_DOWN, RI_MOUSE_HWHEEL, RI_MOUSE_WHEEL, SetWindowLongPtrW,
        WM_INPUT, WM_KEYFIRST, WM_MOUSELAST, WM_SYSKEYDOWN, WS_POPUP,
    };

    use super::*;
    use crate::input::{TEST_LOCK, capture, last_release_trigger, subscribe, user32_module};

    /// A record with room to spare, so that its kind decides what is read.
    fn record(kind: u32) -> RAWINPUT {
        // SAFETY: a RAWINPUT of zeros is a valid one.
        let mut record: RAWINPUT = unsafe { std::mem::zeroed() };
        record.header.dwType = kind;
        record.header.dwSize = size_of::<RAWINPUT>() as u32;
        record
    }

    fn mouse(flags: u16, buttons: u32, at: (i32, i32)) -> RAWINPUT {
        let mut record = record(RIM_TYPEMOUSE);
        // SAFETY: the mouse is the variant of this record.
        unsafe {
            record.data.mouse.usFlags = flags;
            record.data.mouse.ulRawButtons = 1;
            record.data.mouse.Anonymous.Anonymous.usButtonFlags = buttons as u16;
            record.data.mouse.Anonymous.Anonymous.usButtonData = 120;
            (record.data.mouse.lLastX, record.data.mouse.lLastY) = at;
        }
        record
    }

    fn mouse_of(record: &RAWINPUT) -> RAWMOUSE {
        // SAFETY: the mouse is the variant of this record.
        unsafe { record.data.mouse }
    }

    fn key(flags: u32) -> RAWINPUT {
        let mut record = record(RIM_TYPEKEYBOARD);
        // SAFETY: the keyboard is the variant of this record.
        unsafe {
            record.data.keyboard.Flags = flags as u16;
            record.data.keyboard.MakeCode = 30;
            record.data.keyboard.VKey = 0x41;
        }
        record
    }

    fn key_of(record: &RAWINPUT) -> RAWKEYBOARD {
        // SAFETY: the keyboard is the variant of this record.
        unsafe { record.data.keyboard }
    }

    fn held(mut record: RAWINPUT) -> RAWINPUT {
        // SAFETY: a whole record.
        unsafe { hold_raw(&mut record) };
        record
    }

    #[test]
    fn a_mouse_record_keeps_only_what_was_let_go() {
        let buttons =
            RI_MOUSE_BUTTON_1_DOWN | RI_MOUSE_BUTTON_2_UP | RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL;
        for flags in [0, MOUSE_MOVE_ABSOLUTE] {
            let mouse = mouse_of(&held(mouse(flags, buttons, (-7, 9))));
            assert_eq!((mouse.lLastX, mouse.lLastY, mouse.ulRawButtons), (0, 0, 0));
            assert_eq!(mouse.usFlags, 0, "zero must not be read as a place");
            // SAFETY: the two words of the buttons.
            let buttons = unsafe { mouse.Anonymous.Anonymous };
            assert_eq!(u32::from(buttons.usButtonFlags), RI_MOUSE_BUTTON_2_UP);
            assert_eq!(buttons.usButtonData, 0);
        }
    }

    #[test]
    fn a_key_press_becomes_no_key_and_a_release_stays() {
        let pressed = key_of(&held(key(0)));
        assert_eq!((pressed.VKey, pressed.MakeCode), (NO_KEY, 0));
        let let_go = key_of(&held(key(RI_KEY_BREAK)));
        assert_eq!((let_go.VKey, let_go.MakeCode), (0x41, 30));
    }

    #[test]
    fn a_record_of_another_device_stays() {
        let mut other = mouse(0, RI_MOUSE_WHEEL, (3, 4));
        other.header.dwType = RIM_TYPEHID;
        let after = mouse_of(&held(other));
        assert_eq!((after.lLastX, after.lLastY), (3, 4));
    }

    #[test]
    fn every_record_of_a_buffer_is_held_on_its_border() {
        // The first record says it is shorter than the next border, so the second starts there.
        let mut space = [0u64; 32];
        let first = space.as_mut_ptr().cast::<RAWINPUT>();
        let mut short = mouse(0, 0, (1, 2));
        short.header.dwSize = size_of::<RAWINPUT>() as u32 - 3;
        let second_at = size_of::<RAWINPUT>().next_multiple_of(8);
        // SAFETY: the space holds both records.
        unsafe {
            first.write(short);
            let second = space
                .as_mut_ptr()
                .cast::<u8>()
                .add(second_at)
                .cast::<RAWINPUT>();
            second.write(mouse(0, 0, (5, 6)));
            hold_raw_buffer(first, 2);
            for record in [first.read(), second.read()] {
                let mouse = mouse_of(&record);
                assert_eq!((mouse.lLastX, mouse.lLastY), (0, 0));
            }
        }
    }

    /// What reached the window procedure of a test window.
    static REACHED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    unsafe extern "system" fn keep(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_INPUT || (WM_KEYFIRST..=WM_MOUSELAST).contains(&message) {
            REACHED.lock().expect("reached").push(message);
            return 0;
        }
        // SAFETY: the arguments of this call.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    fn window() -> HWND {
        let class = crate::ffi::wide("STATIC");
        // SAFETY: a window of the system's own class that is not shown, on this thread, and a
        // window procedure with the signature of one.
        unsafe {
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                8,
                8,
                0,
                0,
                0,
                std::ptr::null(),
            );
            assert_ne!(window, 0, "a window");
            SetWindowLongPtrW(window, GWLP_WNDPROC, keep as *const () as isize);
            window
        }
    }

    /// Whether a dispatched message reaches the window.
    fn reaches(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let message = MSG {
            hwnd: window,
            message,
            wParam: wparam,
            lParam: lparam,
            time: 0,
            pt: POINT { x: 0, y: 0 },
        };
        REACHED.lock().expect("reached").clear();
        // SAFETY: a message of a window of this thread.
        unsafe { DispatchMessageW(&message) };
        REACHED.lock().expect("reached").pop().is_some()
    }

    #[test]
    fn a_held_place_keeps_its_sign() {
        for place in [(0, 0), (-1920, 540), (10, -1080), (i32::MIN, i32::MAX)] {
            assert_eq!(unpack(pack(place.0, place.1)), place);
        }
    }

    /// Where the pointer was put by [`restore`].
    static PUT: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn put(x: i32, y: i32) -> BOOL {
        PUT.lock().expect("put").push((x, y));
        1
    }

    /// The pointer is held, moved where the game puts it, and put back there at the release, but
    /// not for a player who is in another program.
    fn the_pointer_is_held() {
        let rect = RECT {
            left: 1,
            top: 1,
            right: 2,
            bottom: 2,
        };
        let clipped = || {
            let mut now = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: a place for the answer.
            unsafe { GetClipCursor(&mut now) };
            (now.left, now.top, now.right, now.bottom)
        };
        let before = clipped();
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: plain calls, with a place for the answer. None of them reaches the system.
        unsafe {
            assert_ne!(SetCursorPos(-100, 55), 0);
            assert_ne!(GetCursorPos(&mut at), 0);
            assert_eq!((at.x, at.y), (-100, 55));
            assert_ne!(ClipCursor(&rect), 0);
        }
        assert_eq!(clipped(), before, "the lock was answered and not done");

        let real = SET_POINTER_TRAMPOLINE.swap(put as *const () as usize, Ordering::AcqRel);
        restore(false);
        restore(true);
        SET_POINTER_TRAMPOLINE.store(real, Ordering::Release);
        assert_eq!(*PUT.lock().expect("put"), [(-100, 55)]);
    }

    #[test]
    fn the_detours_hold_back_only_while_captured() {
        use InputEvent::{KeyDown, KeyUp, MouseButtonDown, MouseButtonUp, MouseMove, MouseWheel};

        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = release(ReleaseTrigger::UiClose);
        let mut subscription = subscribe().expect("subscribe");
        assert!(install(user32_module()), "the detours");
        let (game, other) = (window(), window());
        let place = |x: i16, y: i16| {
            (u32::from(x.cast_unsigned()) | u32::from(y.cast_unsigned()) << 16) as LPARAM
        };
        // Down, up and wheel of a notch towards the player, as their messages say it.
        let messages = [
            (WM_MOUSEMOVE, 0, place(10, -3)),
            (WM_MOUSEMOVE, 0, place(14, -5)),
            (WM_LBUTTONDOWN, 0, 0),
            (WM_LBUTTONUP, 0, 0),
            (WM_KEYDOWN, 0x41, 0),
            (WM_CHAR, 0x61, 0),
            (WM_KEYUP, 0x41, 0),
            (WM_MOUSEWHEEL, 0xFF88 << 16, 0),
            (WM_SYSKEYDOWN, 0x73, 0),
            (WM_INPUT, 0, 0),
        ];
        let reached = |window| {
            messages
                .iter()
                .filter(|(message, wparam, lparam)| reaches(window, *message, *wparam, *lparam))
                .map(|(message, ..)| *message)
                .collect::<Vec<_>>()
        };
        let all: Vec<u32> = messages.iter().map(|(message, ..)| *message).collect();

        set_game_window(0);
        begin();
        capture().expect("capture");
        assert_eq!(reached(game), all, "no window is known yet");

        set_game_window(game as usize);
        assert_eq!(
            reached(game),
            [WM_LBUTTONUP, WM_KEYUP, WM_SYSKEYDOWN, WM_INPUT]
        );
        assert_eq!(reached(other), all, "another window keeps working");
        let mut events = Vec::with_capacity(16);
        subscription.drain(&mut events);
        assert_eq!(
            events,
            [
                MouseMove { dx: 4, dy: -2 },
                MouseButtonDown(MouseButton::Left),
                MouseButtonUp(MouseButton::Left),
                KeyDown(Key(0x41)),
                KeyUp(Key(0x41)),
                MouseWheel { delta: -1 },
            ]
        );

        // Reads that fail or ask for a size stay as they are.
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let mut record = mouse(0, 0, (3, 4));
        let mut size = size_of::<RAWINPUT>() as u32;
        // SAFETY: the buffer is as large as it is said to be; no raw input was ever registered, so
        // the handle is none and the queue is empty.
        unsafe {
            let data = std::ptr::from_mut(&mut record).cast();
            assert_eq!(
                GetRawInputData(0, RID_INPUT, data, &mut size, header),
                u32::MAX
            );
            let mut needed = 0;
            assert_eq!(
                GetRawInputBuffer(std::ptr::null_mut(), &mut needed, header),
                0
            );
        }
        assert_eq!(mouse_of(&record).lLastX, 3);

        the_pointer_is_held();

        focus_seen(true);
        assert!(captured());
        focus_seen(false);
        assert!(!captured());
        assert_eq!(last_release_trigger(), Some(ReleaseTrigger::FocusLost));
        assert_eq!(reached(game), all, "nothing is held after the release");

        set_game_window(0);
        // SAFETY: windows of this thread.
        unsafe {
            DestroyWindow(game);
            DestroyWindow(other);
        }
    }
}
