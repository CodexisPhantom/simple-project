//! The host page's browser, without a window, and what CEF tells of it.
//!
//! The structures are CEF's C ones and live as long as the process, so their reference counts do
//! nothing. What CEF hands to a callback comes with a reference that the callback gives back.

use std::ffi::{c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cef_dll_sys::{
    cef_accelerated_paint_info_t, cef_app_t, cef_base_ref_counted_t, cef_browser_process_handler_t,
    cef_browser_settings_t, cef_browser_t, cef_client_t, cef_command_line_t, cef_dialog_handler_t,
    cef_dictionary_value_t, cef_display_handler_t, cef_download_handler_t, cef_errorcode_t,
    cef_file_dialog_callback_t, cef_file_dialog_mode_t, cef_frame_t, cef_life_span_handler_t,
    cef_load_handler_t, cef_log_severity_t, cef_paint_element_type_t, cef_popup_features_t,
    cef_process_id_t, cef_process_message_t, cef_rect_t, cef_render_handler_t,
    cef_render_process_handler_t, cef_request_context_handler_t, cef_request_context_settings_t,
    cef_request_handler_t, cef_request_t, cef_screen_info_t, cef_string_list_t, cef_string_t,
    cef_task_t, cef_termination_status_t, cef_thread_id_t, cef_window_info_t,
    cef_window_open_disposition_t,
};

use super::{api, requests, say, sys, view};
use crate::serve::{self, HOST_URL};
use crate::wire::FromHelper;

/// Where the host page's own script comes from.
const HOST_SCRIPT: &str = "https://app.sixm/host.js";
/// The paints in a second that the client asked for.
pub(super) static MAX_FPS: AtomicU32 = AtomicU32::new(60);
/// The adapter of the game, if there is a game.
pub(super) static ADAPTER: OnceLock<u64> = OnceLock::new();
/// Whether the paints are asked for as shared textures: not on an adapter that draws on the CPU.
pub(super) static SHARES_TEXTURES: AtomicBool = AtomicBool::new(true);
/// Nothing of the browser reaches a network (ui.md §10). The request handler answers what a page
/// asks for, but WebRTC, DNS prefetch, preconnect and Chromium's own services do not ask it.
const SWITCHES: [(&str, &str); 6] = [
    ("host-resolver-rules", "MAP * ~NOTFOUND"),
    // A proxy that is none, for this computer's own addresses too.
    ("proxy-server", "0.0.0.0:1"),
    ("proxy-bypass-list", "<-loopback>"),
    ("webrtc-ip-handling-policy", "disable_non_proxied_udp"),
    ("disable-background-networking", ""),
    ("disable-component-update", ""),
];
/// How often the helper says that CEF's UI thread still runs, and asks the focused page whether it
/// answers, which it has to at least once a second (ui.md §7).
const ALIVE_MS: i64 = 500;

#[repr(C)]
struct App {
    // First, so that a pointer to it is one to `App`.
    app: cef_app_t,
    process: cef_browser_process_handler_t,
    renderer: cef_render_process_handler_t,
}

#[repr(C)]
struct Client {
    // First, like above.
    client: cef_client_t,
    render: cef_render_handler_t,
    load: cef_load_handler_t,
    request: cef_request_handler_t,
    life_span: cef_life_span_handler_t,
    download: cef_download_handler_t,
    dialog: cef_dialog_handler_t,
    display: cef_display_handler_t,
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
    it.app.on_before_command_line_processing = Some(on_command_line);
    it.app.get_render_process_handler = Some(renderer_handler);
    it.renderer.base = base::<cef_render_process_handler_t>();
    it.renderer.on_process_message_received = Some(on_ping);
    it.process.base = base::<cef_browser_process_handler_t>();
    it.process.on_context_initialized = Some(on_context_initialized);
    it.process.on_before_child_process_launch = Some(on_child);
    Box::into_raw(it).cast()
}

unsafe extern "C" fn process_handler(this: *mut cef_app_t) -> *mut cef_browser_process_handler_t {
    // SAFETY: CEF calls this with the pointer of `app`, which is the start of an `App`.
    unsafe { &raw mut (*this.cast::<App>()).process }
}

unsafe extern "C" fn renderer_handler(this: *mut cef_app_t) -> *mut cef_render_process_handler_t {
    // SAFETY: CEF calls this with the pointer of `app`, which is the start of an `App`.
    unsafe { &raw mut (*this.cast::<App>()).renderer }
}

/// Whether `message` is the one of this name.
///
/// # Safety
/// `message` is a message of CEF, or null.
unsafe fn is_named(message: *mut cef_process_message_t, name: &str) -> bool {
    // SAFETY: the caller says what it is, and the function takes it.
    let said = unsafe {
        let get = message.as_ref().and_then(|it| it.get_name);
        requests::owned(get.map_or(std::ptr::null_mut(), |get| get(message)))
    };
    said == name
}

/// In the process of a page, on its main thread: a page that hangs never gets here, and script
/// of a page cannot answer in its place.
unsafe extern "C" fn on_ping(
    _: *mut cef_render_process_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    _: cef_process_id_t,
    message: *mut cef_process_message_t,
) -> c_int {
    // SAFETY: CEF passes a message or nothing.
    let is_ping = unsafe { is_named(message, "sixm.ping") };
    if is_ping {
        view::send_message(frame, cef_process_id_t::PID_BROWSER, "sixm.alive");
    }
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
        release(message);
    }
    c_int::from(is_ping)
}

/// The answer of a page's process to [`view::ask_focused`].
unsafe extern "C" fn on_alive(
    _: *mut cef_client_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    _: cef_process_id_t,
    message: *mut cef_process_message_t,
) -> c_int {
    // SAFETY: CEF passes a message or nothing, and a frame or nothing, whose function takes it.
    let (is_alive, url) = unsafe {
        let get = frame.as_ref().and_then(|it| it.get_url);
        let url = requests::owned(get.map_or(std::ptr::null_mut(), |get| get(frame)));
        (is_named(message, "sixm.alive"), url)
    };
    // By where the frame is, not by what the message says.
    if is_alive
        && let Some(page) = requests::page_at(&url)
        && page == view::focused()
    {
        say(&FromHelper::Renewed { page });
    }
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
        release(message);
    }
    c_int::from(is_alive)
}

/// Adds [`SWITCHES`] to the browser process, which hands on what the others need.
unsafe extern "C" fn on_command_line(
    _: *mut cef_app_t,
    process_type: *const cef_string_t,
    command_line: *mut cef_command_line_t,
) {
    // SAFETY: CEF passes a string or nothing.
    let is_browser = unsafe { process_type.as_ref() }.is_none_or(|it| it.length == 0);
    if is_browser {
        for (name, value) in SWITCHES {
            // SAFETY: CEF passes a command line or nothing.
            unsafe { append_switch(command_line, name, value) };
        }
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(command_line) };
}

/// # Safety
/// `command_line` is a command line of CEF, or null.
unsafe fn append_switch(command_line: *mut cef_command_line_t, name: &str, value: &str) {
    // SAFETY: the caller says what it is.
    let append = unsafe { command_line.as_ref() }.and_then(|it| it.append_switch_with_value);
    if let Some(append) = append {
        let mut name: Vec<u16> = name.encode_utf16().collect();
        let mut value: Vec<u16> = value.encode_utf16().collect();
        let (name, value) = (sys::string(&mut name), sys::string(&mut value));
        // SAFETY: the function of that command line, with strings that live until it returns.
        unsafe { append(command_line, &name, &value) };
    }
}

/// Tells each process of CEF the adapter of the game. The GPU process is the one that reads it, and
/// Chromium does not hand this switch on by itself (`ui/gl/gl_switches.cc`).
unsafe extern "C" fn on_child(
    _: *mut cef_browser_process_handler_t,
    command_line: *mut cef_command_line_t,
) {
    if let Some(adapter) = ADAPTER.get() {
        // `HighPart,LowPart` of the LUID, the first of them signed.
        let value = format!("{},{}", (adapter >> 32) as u32 as i32, *adapter as u32);
        // SAFETY: CEF passes a command line or nothing.
        unsafe { append_switch(command_line, "use-adapter-luid", &value) };
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(command_line) };
}

fn client() -> *mut cef_client_t {
    // SAFETY: zero is a valid value of all of them, as in `app`.
    let mut it: Box<Client> = Box::new(unsafe { std::mem::zeroed() });
    it.client.base = base::<cef_client_t>();
    it.client.get_render_handler = Some(render_handler);
    it.client.get_load_handler = Some(load_handler);
    it.client.get_request_handler = Some(request_handler);
    it.render.base = base::<cef_render_handler_t>();
    it.render.get_view_rect = Some(view_rect);
    it.render.get_screen_info = Some(screen_info);
    it.render.on_accelerated_paint = Some(accelerated_paint);
    it.render.on_paint = Some(cpu_paint);
    it.client.on_process_message_received = Some(on_alive);
    it.load.base = base::<cef_load_handler_t>();
    it.load.on_load_end = Some(on_load_end);
    it.load.on_load_error = Some(on_load_error);
    it.request.base = base::<cef_request_handler_t>();
    it.request.on_render_process_terminated = Some(on_renderer_gone);
    it.request.get_resource_request_handler = Some(requests::for_request);
    it.request.on_before_browse = Some(on_before_browse);
    // The sandbox of the frames keeps a page from most of these already (host.js).
    it.client.get_life_span_handler = Some(life_span_handler);
    it.client.get_download_handler = Some(download_handler);
    it.client.get_dialog_handler = Some(dialog_handler);
    it.client.get_display_handler = Some(display_handler);
    it.life_span.base = base::<cef_life_span_handler_t>();
    it.life_span.on_before_popup = Some(on_before_popup);
    it.download.base = base::<cef_download_handler_t>();
    it.download.can_download = Some(can_download);
    it.dialog.base = base::<cef_dialog_handler_t>();
    it.dialog.on_file_dialog = Some(on_file_dialog);
    it.display.base = base::<cef_display_handler_t>();
    it.display.on_console_message = Some(on_console_message);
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
handler!(life_span_handler, life_span, cef_life_span_handler_t);
handler!(download_handler, download, cef_download_handler_t);
handler!(dialog_handler, dialog, cef_dialog_handler_t);
handler!(display_handler, display, cef_display_handler_t);

fn log(text: String) {
    say(&FromHelper::Log { text });
}

/// The first 512 letters of `text`: a frame has room for no more than that.
fn short(text: &str) -> String {
    text.chars().take(512).collect()
}

unsafe extern "C" fn on_before_browse(
    _: *mut cef_request_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    request: *mut cef_request_t,
    _: c_int,
    _: c_int,
) -> c_int {
    // SAFETY: CEF passes a request and a frame or nothing, and their functions take them.
    let (url, current, is_top) = unsafe {
        let get = frame.as_ref().and_then(|it| it.get_url);
        let current = requests::owned(get.map_or(std::ptr::null_mut(), |get| get(frame)));
        (requests::url_of(request), current, is_main(frame))
    };
    let may = serve::may_navigate(&current, &url, is_top);
    requests::trace(|| {
        let (from, to) = (requests::traced(&current), requests::traced(&url));
        format!("a frame at `{from}` goes to {to}: {may}")
    });
    if !may {
        log(format!("a navigation to {} is refused", short(&url)));
    }
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
        release(request);
    }
    c_int::from(!may)
}

unsafe extern "C" fn on_before_popup(
    _: *mut cef_life_span_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    _: c_int,
    _: *const cef_string_t,
    _: *const cef_string_t,
    _: cef_window_open_disposition_t,
    _: c_int,
    _: *const cef_popup_features_t,
    _: *mut cef_window_info_t,
    _: *mut *mut cef_client_t,
    _: *mut cef_browser_settings_t,
    _: *mut *mut cef_dictionary_value_t,
    _: *mut c_int,
) -> c_int {
    log("a new window is refused".to_owned());
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
    }
    1
}

unsafe extern "C" fn can_download(
    _: *mut cef_download_handler_t,
    browser: *mut cef_browser_t,
    _: *const cef_string_t,
    _: *const cef_string_t,
) -> c_int {
    log("a download is refused".to_owned());
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
    0
}

/// No dialog that lets a player pick a file for a page.
unsafe extern "C" fn on_file_dialog(
    _: *mut cef_dialog_handler_t,
    browser: *mut cef_browser_t,
    _: cef_file_dialog_mode_t,
    _: *const cef_string_t,
    _: *const cef_string_t,
    _: cef_string_list_t,
    _: cef_string_list_t,
    _: cef_string_list_t,
    callback: *mut cef_file_dialog_callback_t,
) -> c_int {
    log("a file dialog is refused".to_owned());
    // SAFETY: CEF passes a callback or nothing, and its function takes it.
    unsafe {
        if let Some(cancel) = callback.as_ref().and_then(|it| it.cancel) {
            cancel(callback);
        }
        release(browser);
        release(callback);
    }
    1
}

unsafe extern "C" fn on_console_message(
    _: *mut cef_display_handler_t,
    browser: *mut cef_browser_t,
    _: cef_log_severity_t,
    message: *const cef_string_t,
    source: *const cef_string_t,
    line: c_int,
) -> c_int {
    // SAFETY: CEF passes strings or nothing.
    let (message, source) = unsafe { (requests::borrowed(message), requests::borrowed(source)) };
    let settled = (source == HOST_SCRIPT)
        .then(|| message.strip_prefix("sixm:settled ")?.parse().ok())
        .flatten();
    match settled {
        Some(count) => view::settled(count),
        None => log(format!("{}:{line}: {}", short(&source), short(&message))),
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
    // The client's log has it.
    1
}

/// The context of the pages: in memory, with the rule for the requests that have no browser.
fn request_context() -> *mut cef_dll_sys::cef_request_context_t {
    // SAFETY: zero is a valid value of both: no path, so nothing is kept on disk, and null functions.
    let mut settings: cef_request_context_settings_t = unsafe { std::mem::zeroed() };
    settings.size = size_of::<cef_request_context_settings_t>();
    // SAFETY: as above.
    let mut handler: Box<cef_request_context_handler_t> = Box::new(unsafe { std::mem::zeroed() });
    handler.base = base::<cef_request_context_handler_t>();
    handler.get_resource_request_handler = Some(requests::for_request_without_browser);
    // SAFETY: the settings have their size, and the handler lives as long as the process.
    unsafe { (api().create_context)(&settings, Box::into_raw(handler)) }
}

unsafe extern "C" fn on_context_initialized(_: *mut cef_browser_process_handler_t) {
    // SAFETY: zero is a valid value of every field of both.
    let mut window: cef_window_info_t = unsafe { std::mem::zeroed() };
    window.size = size_of::<cef_window_info_t>();
    window.windowless_rendering_enabled = 1;
    window.shared_texture_enabled = c_int::from(SHARES_TEXTURES.load(Ordering::Relaxed));
    // SAFETY: see above.
    let mut settings: cef_browser_settings_t = unsafe { std::mem::zeroed() };
    // The types have the experimental fields of CEF at their end, and the library does not: it
    // refuses a structure that claims to be longer than its own.
    settings.size = std::mem::offset_of!(cef_browser_settings_t, ax_viewport_collapse);
    settings.windowless_frame_rate =
        c_int::try_from(MAX_FPS.load(Ordering::Relaxed)).unwrap_or(c_int::MAX);
    let mut url: Vec<u16> = HOST_URL.encode_utf16().collect();
    let url = sys::string(&mut url);
    let context = request_context();
    // SAFETY: the structures have their size, the string lives until the call returns, the client
    // lives as long as the process, and CEF takes the reference of the context.
    let made = unsafe {
        (api().create_browser)(
            &window,
            client(),
            &url,
            &settings,
            std::ptr::null_mut(),
            context,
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
    view::ask_focused();
    post(task);
}

unsafe extern "C" fn view_rect(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    rect: *mut cef_rect_t,
) {
    // SAFETY: CEF passes a rectangle to fill, or nothing.
    if let Some(rect) = unsafe { rect.as_mut() } {
        *rect = view::rect();
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
}

/// The pixels per CSS pixel of the game's window.
unsafe extern "C" fn screen_info(
    _: *mut cef_render_handler_t,
    browser: *mut cef_browser_t,
    info: *mut cef_screen_info_t,
) -> c_int {
    // SAFETY: CEF passes a structure to fill, or nothing.
    if let Some(info) = unsafe { info.as_mut() } {
        info.device_scale_factor = view::scale();
        info.depth = 32;
        info.depth_per_component = 8;
        info.rect = view::rect();
        info.available_rect = info.rect;
    }
    // SAFETY: the reference that came with the call.
    unsafe { release(browser) };
    1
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
        view::painted(info.shared_texture_handle);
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
            // SAFETY: CEF passes a frame or nothing, and the function takes it.
            let identifier = unsafe {
                let get = frame.as_ref().and_then(|it| it.get_identifier);
                requests::owned(get.map_or(std::ptr::null_mut(), |get| get(frame)))
            };
            view::loaded(page, identifier);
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
