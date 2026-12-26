//! The one browser as the game sees it: how large it is, where its frames are, which of them has the
//! keyboard and the mouse, and whether that one still answers.

use std::collections::BTreeMap;
use std::ffi::c_int;
use std::os::windows::io::RawHandle;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use cef_dll_sys::{
    cef_browser_host_t, cef_key_event_t, cef_key_event_type_t, cef_mouse_button_type_t,
    cef_mouse_event_t, cef_paint_element_type_t, cef_process_id_t, cef_rect_t,
};
use sixm_telemetry::{Clock as _, SystemClock};
use sixm_ui::{MouseButton, Point, UiInput};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, ToUnicodeEx,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::browser::{ADAPTER, release};
use super::{api, requests, say, sys};
use crate::input::{ALT, CAPS_LOCK, CONTROL, Event, SHIFT, Translator};
use crate::paint::Painter;
use crate::wire::FromHelper;

/// The size of the view in CSS pixels and the pixels per CSS pixel. Until the client says, a
/// usual screen.
#[derive(Clone, Copy)]
struct Size {
    width: f32,
    height: f32,
    scale: f32,
}

static SIZE: Mutex<Size> = Mutex::new(Size {
    width: 1280.0,
    height: 720.0,
    scale: 1.0,
});
/// Where each page is in the view, in CSS pixels.
static ORIGINS: Mutex<BTreeMap<u32, (f32, f32)>> = Mutex::new(BTreeMap::new());
/// CEF's identifier of the frame of each page that has loaded: a page can change its name, not this.
static FRAMES: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
/// The page that has the focus. 0: none.
static FOCUSED: AtomicU32 = AtomicU32::new(0);
static INPUT: Mutex<Option<Translator>> = Mutex::new(None);
static PAINTER: Mutex<Option<Painter>> = Mutex::new(None);
/// How often the client has changed what is seen: `Show` and `Resize`.
static CHANGES: AtomicU32 = AtomicU32::new(0);
/// How many of those the host page has drawn.
static SETTLED: AtomicU32 = AtomicU32::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn focused() -> u32 {
    FOCUSED.load(Ordering::Relaxed)
}

/// The view, for CEF.
pub(super) fn rect() -> cef_rect_t {
    let size = *lock(&SIZE);
    let pixels = |it: f32| (it.round() as c_int).max(1);
    cef_rect_t {
        x: 0,
        y: 0,
        width: pixels(size.width),
        height: pixels(size.height),
    }
}

/// Pixels per CSS pixel.
pub(super) fn scale() -> f32 {
    lock(&SIZE).scale
}

/// Calls `with` the host of the browser, once it is there.
fn with_host(with: impl FnOnce(*mut cef_browser_host_t, &cef_browser_host_t)) {
    let Some(browser) = requests::browser() else {
        return;
    };
    // SAFETY: the browser that the helper keeps, and its own function.
    let host = unsafe {
        let get = browser.as_ref().and_then(|it| it.get_host);
        get.map_or(std::ptr::null_mut(), |get| get(browser))
    };
    // SAFETY: a host with a reference of ours, or null.
    if let Some(functions) = unsafe { host.as_ref() } {
        with(host, functions);
    }
    // SAFETY: the reference that came with the host.
    unsafe { release(host) };
}

pub(super) fn resize(width: f32, height: f32, scale: f32) {
    if ![width, height, scale]
        .iter()
        .all(|it| it.is_finite() && *it > 0.0)
    {
        return;
    }
    *lock(&SIZE) = Size {
        width,
        height,
        scale,
    };
    with_host(|host, it| {
        if let Some(changed) = it.notify_screen_info_changed {
            // SAFETY: the function of that host.
            unsafe { changed(host) };
        }
        if let Some(resized) = it.was_resized {
            // SAFETY: as above.
            unsafe { resized(host) };
        }
    });
}

pub(super) fn frame_rate(fps: u32) {
    with_host(|host, it| {
        if let Some(set) = it.set_windowless_frame_rate {
            // SAFETY: the function of that host.
            unsafe { set(host, c_int::try_from(fps).unwrap_or(c_int::MAX)) };
        }
    });
}

pub(super) fn show(page: u32, visible: bool, x: f32, y: f32, width: f32, height: f32, z: u8) {
    // JSON has no number that is not finite, so none comes over the pipe.
    lock(&ORIGINS).insert(page, (x, y));
    requests::run(&format!(
        "sixm.show({page}, {visible}, {x}, {y}, {width}, {height}, {z})"
    ));
}

/// What is seen has changed. The host page says when it has drawn it: a paint that was under way
/// before then is of what is gone.
pub(super) fn changed() {
    let count = CHANGES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    requests::run(&format!("sixm.settled({count})"));
}

/// The host page has drawn the first `count` changes. It is painted again, so that the client gets a
/// picture that it takes also when nothing moves.
pub(super) fn settled(count: u32) {
    // A page can name its script like the host's and say this itself. So it never goes back and
    // never passes what the client did.
    SETTLED.fetch_max(
        count.min(CHANGES.load(Ordering::Relaxed)),
        Ordering::Relaxed,
    );
    repaint();
}

fn repaint() {
    with_host(|host, it| {
        if let Some(invalidate) = it.invalidate {
            // SAFETY: the function of that host.
            unsafe { invalidate(host, cef_paint_element_type_t::PET_VIEW) };
        }
    });
}

/// The browser painted the view into the texture behind `source`, which lives until this returns.
pub(super) fn painted(source: RawHandle) {
    let after = SETTLED.load(Ordering::Relaxed);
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
        repaint();
    }
}

/// The page has loaded into the frame with this identifier.
pub(super) fn loaded(page: u32, frame: String) {
    lock(&FRAMES).insert(page, frame);
}

pub(super) fn destroyed(page: u32) {
    lock(&ORIGINS).remove(&page);
    lock(&FRAMES).remove(&page);
    if FOCUSED
        .compare_exchange(page, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        *lock(&INPUT) = None;
    }
}

pub(super) fn focus(page: u32) {
    FOCUSED.store(page, Ordering::Relaxed);
    if let Some(translator) = lock(&INPUT).as_mut() {
        translator.reset();
    }
    with_host(|host, it| {
        if let Some(set) = it.set_focus {
            // SAFETY: the function of that host.
            unsafe { set(host, c_int::from(page != 0)) };
        }
    });
    requests::run(&format!("sixm.focus({page})"));
}

/// Hands what the player did to the browser, whose focused frame gets it.
pub(super) fn input(page: u32, input: &UiInput) {
    if page == 0 || page != focused() {
        return;
    }
    let (x, y) = lock(&ORIGINS).get(&page).copied().unwrap_or_default();
    let event = {
        let mut it = lock(&INPUT);
        let now = SystemClock.monotonic_us().0 / 1_000;
        it.get_or_insert_with(Translator::default)
            .take(input, Point { x, y }, now)
    };
    let Some(event) = event else {
        return;
    };
    with_host(|host, it| send(host, it, event));
}

fn send(host: *mut cef_browser_host_t, it: &cef_browser_host_t, event: Event) {
    let mouse = |x, y, modifiers| cef_mouse_event_t { x, y, modifiers };
    match event {
        Event::Move { x, y, modifiers } => {
            if let Some(send) = it.send_mouse_move_event {
                // SAFETY: the function of that host, with an event that lives until it returns.
                unsafe { send(host, &mouse(x, y, modifiers), 0) };
            }
        }
        Event::Click {
            x,
            y,
            button,
            down,
            count,
            modifiers,
        } => {
            let button = match button {
                MouseButton::Middle => cef_mouse_button_type_t::CEF_MOUSE_BUTTON_MIDDLE,
                MouseButton::Right => cef_mouse_button_type_t::CEF_MOUSE_BUTTON_RIGHT,
                _ => cef_mouse_button_type_t::CEF_MOUSE_BUTTON_LEFT,
            };
            if let Some(send) = it.send_mouse_click_event {
                let at = mouse(x, y, modifiers);
                // SAFETY: as above.
                unsafe { send(host, &at, button, c_int::from(!down), count) };
            }
        }
        Event::Wheel {
            x,
            y,
            delta,
            modifiers,
        } => {
            if let Some(send) = it.send_mouse_wheel_event {
                // A notch is 120, as Windows counts them.
                let delta = delta.saturating_mul(120);
                // SAFETY: as above.
                unsafe { send(host, &mouse(x, y, modifiers), 0, delta) };
            }
        }
        Event::Key {
            code,
            down,
            modifiers,
        } => keys(host, it, code, down, modifiers),
    }
}

/// A key, and the letters it types: a browser wants both.
fn keys(
    host: *mut cef_browser_host_t,
    it: &cef_browser_host_t,
    code: u16,
    down: bool,
    modifiers: u32,
) {
    let Some(send) = it.send_key_event else {
        return;
    };
    // SAFETY: takes numbers.
    let scan = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_VSC_EX) };
    // The `lParam` of the message Windows would have sent.
    let extended = u32::from(scan & 0xff00 != 0) << 24;
    let released = if down { 0 } else { 0xc000_0000 };
    let native = 1 | ((scan & 0xff) << 16) | extended | released;
    // Alt alone, not Alt Gr.
    let is_system_key = c_int::from(modifiers & ALT != 0 && modifiers & CONTROL == 0);
    // SAFETY: zero is a valid value of every field.
    let mut event: cef_key_event_t = unsafe { std::mem::zeroed() };
    event.size = size_of::<cef_key_event_t>();
    event.type_ = if down {
        cef_key_event_type_t::CEF_KEY_EVENT_RAWKEYDOWN
    } else {
        cef_key_event_type_t::CEF_KEY_EVENT_KEYUP
    };
    event.modifiers = modifiers;
    event.windows_key_code = c_int::from(code);
    event.native_key_code = native as c_int;
    event.is_system_key = is_system_key;
    // SAFETY: the function of that host, with an event that lives until it returns.
    unsafe { send(host, &event) };
    if !down {
        return;
    }
    for unit in typed(code, scan, modifiers) {
        event.type_ = cef_key_event_type_t::CEF_KEY_EVENT_CHAR;
        event.windows_key_code = c_int::from(unit);
        event.character = unit;
        event.unmodified_character = unit;
        // SAFETY: as above.
        unsafe { send(host, &event) };
    }
}

/// What the key types with what is held, in the layout of the window in front: the game's.
fn typed(code: u16, scan: u32, modifiers: u32) -> Vec<u16> {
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

/// Asks the frame of the focused page whether its renderer's main thread still takes messages.
pub(super) fn ask_focused() {
    let identifier = lock(&FRAMES).get(&focused()).cloned();
    let (Some(browser), Some(identifier)) = (requests::browser(), identifier) else {
        return;
    };
    let mut identifier: Vec<u16> = identifier.encode_utf16().collect();
    let identifier = sys::string(&mut identifier);
    // SAFETY: the browser that the helper keeps, and its own function.
    let frame = unsafe {
        let get = browser.as_ref().and_then(|it| it.get_frame_by_identifier);
        get.map_or(std::ptr::null_mut(), |get| get(browser, &identifier))
    };
    send_message(frame, cef_process_id_t::PID_RENDERER, "sixm.ping");
    // SAFETY: the reference that came with the frame.
    unsafe { release(frame) };
}

/// Sends a message of nothing but its name to the other process of `frame`.
pub(super) fn send_message(frame: *mut cef_dll_sys::cef_frame_t, to: cef_process_id_t, name: &str) {
    // SAFETY: a frame of CEF, or null.
    let Some(send) = (unsafe { frame.as_ref() }).and_then(|it| it.send_process_message) else {
        return;
    };
    let mut name: Vec<u16> = name.encode_utf16().collect();
    let name = sys::string(&mut name);
    // SAFETY: CEF copies the name, and takes the reference of the message that it gives.
    unsafe {
        let message = (api().process_message)(&name);
        if !message.is_null() {
            send(frame, to, message);
        }
    }
}
