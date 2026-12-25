//! The host page's browser, without a window, and what CEF tells of it.
//!
//! The structures are CEF's C ones and live as long as the process, so their reference counts do
//! nothing. What CEF hands to a callback comes with a reference that the callback gives back.

use std::ffi::c_int;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use cef_dll_sys::{
    cef_app_t, cef_base_ref_counted_t, cef_browser_process_handler_t, cef_browser_settings_t,
    cef_browser_t, cef_client_t, cef_command_line_t, cef_errorcode_t, cef_frame_t,
    cef_load_handler_t, cef_rect_t, cef_render_handler_t, cef_request_handler_t, cef_string_t,
    cef_task_t, cef_termination_status_t, cef_thread_id_t, cef_window_info_t,
};

use super::{api, requests, say, sys};
use crate::wire::FromHelper;

/// The paints in a second that the client asked for.
pub(super) static MAX_FPS: AtomicU32 = AtomicU32::new(60);
/// The adapter of the game, if there is a game.
pub(super) static ADAPTER: OnceLock<u64> = OnceLock::new();
/// How often the helper says that CEF's UI thread still runs.
const ALIVE_MS: i64 = 1_000;

#[repr(C)]
struct App {
    // First, so that a pointer to it is one to `App`.
    app: cef_app_t,
    process: cef_browser_process_handler_t,
}

#[repr(C)]
struct Client {
    // First, like above.
    client: cef_client_t,
    render: cef_render_handler_t,
    load: cef_load_handler_t,
    request: cef_request_handler_t,
}

unsafe extern "C" fn add_ref(_: *mut cef_base_ref_counted_t) {}

unsafe extern "C" fn release_never(_: *mut cef_base_ref_counted_t) -> c_int {
    0
}

unsafe extern "C" fn yes(_: *mut cef_base_ref_counted_t) -> c_int {
    1
}

fn base<T>() -> cef_base_ref_counted_t {
    cef_base_ref_counted_t {
        size: size_of::<T>(),
        add_ref: Some(add_ref),
        release: Some(release_never),
        has_one_ref: Some(yes),
        has_at_least_one_ref: Some(yes),
    }
}

/// Gives back the reference to an object of CEF.
///
/// # Safety
/// `object` is null or a reference counted structure of CEF, which starts with its base, and the
/// caller owns a reference that it does not use again.
pub(super) unsafe fn release<T>(object: *mut T) {
    let base = object.cast::<cef_base_ref_counted_t>();
    // SAFETY: the caller says what `object` is.
    if let Some(release) = unsafe { base.as_ref() }.and_then(|it| it.release) {
        // SAFETY: the function of that object, called once for the reference.
        unsafe { release(base) };
    }
}

/// The application of the browser process. It only says when the browser can be made.
pub(super) fn app() -> *mut cef_app_t {
    // SAFETY: zero is a valid value of both: null functions, which CEF takes as not there.
    let mut it: Box<App> = Box::new(unsafe { std::mem::zeroed() });
    it.app.base = base::<cef_app_t>();
    it.app.get_browser_process_handler = Some(process_handler);
    it.process.base = base::<cef_browser_process_handler_t>();
    it.process.on_context_initialized = Some(on_context_initialized);
    it.process.on_before_child_process_launch = Some(on_child);
    Box::into_raw(it).cast()
}

unsafe extern "C" fn process_handler(this: *mut cef_app_t) -> *mut cef_browser_process_handler_t {
    // SAFETY: CEF calls this with the pointer of `app`, which is the start of an `App`.
    unsafe { &raw mut (*this.cast::<App>()).process }
}

/// Tells each process of CEF the adapter of the game. The GPU process is the one that reads it, and
/// Chromium does not hand this switch on by itself (`ui/gl/gl_switches.cc`).
unsafe extern "C" fn on_child(
    _: *mut cef_browser_process_handler_t,
    command_line: *mut cef_command_line_t,
) {
    // SAFETY: CEF passes a command line or nothing.
    let append = unsafe { command_line.as_ref() }.and_then(|it| it.append_switch_with_value);
    if let (Some(adapter), Some(append)) = (ADAPTER.get(), append) {
        let mut name: Vec<u16> = "use-adapter-luid".encode_utf16().collect();
        // `HighPart,LowPart` of the LUID, the first of them signed.
        let value = format!("{},{}", (adapter >> 32) as u32 as i32, *adapter as u32);
        let mut value: Vec<u16> = value.encode_utf16().collect();
        let (name, value) = (sys::string(&mut name), sys::string(&mut value));
        // SAFETY: the function of that command line, with strings that live until it returns.
        unsafe { append(command_line, &name, &value) };
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(command_line) };
}

fn client() -> *mut cef_client_t {
    // SAFETY: zero is a valid value of all four, as in `app`.
    let mut it: Box<Client> = Box::new(unsafe { std::mem::zeroed() });
    it.client.base = base::<cef_client_t>();
    it.client.get_render_handler = Some(render_handler);
    it.client.get_load_handler = Some(load_handler);
    it.client.get_request_handler = Some(request_handler);
    it.render.base = base::<cef_render_handler_t>();
    it.render.get_view_rect = Some(view_rect);
    it.load.base = base::<cef_load_handler_t>();
    it.load.on_load_end = Some(on_load_end);
    it.load.on_load_error = Some(on_load_error);
    it.request.base = base::<cef_request_handler_t>();
    it.request.on_render_process_terminated = Some(on_renderer_gone);
    it.request.get_resource_request_handler = Some(requests::for_request);
    Box::into_raw(it).cast()
}

macro_rules! handler {
    ($name:ident, $field:ident, $type:ty) => {
        unsafe extern "C" fn $name(this: *mut cef_client_t) -> *mut $type {
            // SAFETY: CEF calls this with the pointer of `client`, which is the start of a `Client`.
            unsafe { &raw mut (*this.cast::<Client>()).$field }
        }
    };
}

handler!(render_handler, render, cef_render_handler_t);
handler!(load_handler, load, cef_load_handler_t);
handler!(request_handler, request, cef_request_handler_t);

unsafe extern "C" fn on_context_initialized(_: *mut cef_browser_process_handler_t) {
    // SAFETY: zero is a valid value of every field of both.
    let mut window: cef_window_info_t = unsafe { std::mem::zeroed() };
    window.size = size_of::<cef_window_info_t>();
    window.windowless_rendering_enabled = 1;
    window.shared_texture_enabled = 1;
    // SAFETY: see above.
    let mut settings: cef_browser_settings_t = unsafe { std::mem::zeroed() };
    // The types have the experimental fields of CEF at their end, and the library does not: it
    // refuses a structure that claims to be longer than its own.
    settings.size = std::mem::offset_of!(cef_browser_settings_t, ax_viewport_collapse);
    settings.windowless_frame_rate =
        c_int::try_from(MAX_FPS.load(Ordering::Relaxed)).unwrap_or(c_int::MAX);
    let mut url: Vec<u16> = requests::HOST_URL.encode_utf16().collect();
    let url = sys::string(&mut url);
    // SAFETY: the structures have their size, the string lives until the call returns, and the
    // client lives as long as the process.
    let made = unsafe {
        (api().create_browser)(
            &window,
            client(),
            &url,
            &settings,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if made != 1 {
        say(&FromHelper::Failed {
            page: 0,
            detail: "the browser cannot be made".to_owned(),
        });
    }
    // SAFETY: zero is a valid value of the task.
    let mut alive: Box<cef_task_t> = Box::new(unsafe { std::mem::zeroed() });
    alive.base = base::<cef_task_t>();
    alive.execute = Some(say_alive);
    post(Box::into_raw(alive));
}

fn post(task: *mut cef_task_t) {
    // SAFETY: the task lives as long as the process, and this is how CEF takes one.
    unsafe { (api().post_delayed_task)(cef_thread_id_t::TID_UI, task, ALIVE_MS) };
}

/// Runs on CEF's UI thread: if that one hangs, the client hears nothing and ends the helper.
unsafe extern "C" fn say_alive(task: *mut cef_task_t) {
    say(&FromHelper::Alive);
    post(task);
}

unsafe extern "C" fn view_rect(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    rect: *mut cef_rect_t,
) {
    // SAFETY: CEF passes a rectangle to fill, or nothing.
    if let Some(rect) = unsafe { rect.as_mut() } {
        *rect = cef_rect_t {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}

/// Whether `frame` is the host page's.
///
/// # Safety
/// `frame` is a frame of CEF, or null.
unsafe fn is_main(frame: *mut cef_frame_t) -> bool {
    // SAFETY: the caller says what it is, and its functions take itself.
    let is_main = unsafe { frame.as_ref().and_then(|it| it.is_main).map(|f| f(frame)) };
    is_main == Some(1)
}

unsafe extern "C" fn on_load_end(
    _: *mut cef_load_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    status: c_int,
) {
    // SAFETY: CEF passes a frame or nothing.
    if unsafe { is_main(frame) } {
        // SAFETY: the reference that came with the call, which is kept.
        unsafe { requests::host_loaded(browser) };
        say(&FromHelper::Loaded { page: 0 });
    } else {
        // SAFETY: as above, and the function takes the frame.
        let url = unsafe {
            let get = frame.as_ref().and_then(|it| it.get_url);
            requests::owned(get.map_or(std::ptr::null_mut(), |get| get(frame)))
        };
        requests::trace(|| format!("{} ended with status {status}", requests::traced(&url)));
        // Without a status it is a navigation that was refused, whose URL may be of another page.
        if let Some(page) = requests::page_at(&url).filter(|_| status != 0) {
            say(&if status < 400 {
                FromHelper::Loaded { page }
            } else {
                FromHelper::Failed {
                    page,
                    detail: format!("its page file does not load: status {status}"),
                }
            });
        }
        // SAFETY: the reference that came with the call.
        unsafe { release(browser) };
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(frame) };
}

unsafe extern "C" fn on_load_error(
    _: *mut cef_load_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    code: cef_errorcode_t,
    _: *const cef_string_t,
    _: *const cef_string_t,
) {
    requests::trace(|| format!("a frame does not load: {code:?}"));
    // A navigation that a page tries and may not make also ends here, and is nothing.
    // SAFETY: CEF passes a frame or nothing.
    if unsafe { is_main(frame) } {
        say(&FromHelper::Failed {
            page: 0,
            detail: format!("the host page does not load: {code:?}"),
        });
    }
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
    }
}

unsafe extern "C" fn on_renderer_gone(
    _: *mut cef_request_handler_t,
    browser: *mut cef_browser_t,
    _: cef_termination_status_t,
    _: c_int,
    _: *const cef_string_t,
) {
    say(&FromHelper::Crashed { page: 0 });
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}
