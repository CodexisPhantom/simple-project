//! The pages of resources in the host page, and what their requests get. What may be loaded is
//! [`crate::serve`]'s rule; the files and the answers of the scripts come from the client.
//!
//! An object made here for CEF is counted: it starts with the reference that CEF gets, and goes
//! with the last one.

use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use cef_dll_sys::{
    cef_base_ref_counted_t, cef_browser_t, cef_callback_t, cef_frame_t, cef_postdataelement_type_t,
    cef_request_context_handler_t, cef_request_handler_t, cef_request_t, cef_resource_handler_t,
    cef_resource_read_callback_t, cef_resource_request_handler_t, cef_response_t, cef_string_t,
    cef_string_userfree_t,
};

use super::browser::release;
use super::{api, say_with, sys};
use crate::client::MOST_TEXT;
use crate::serve::{self, HOST_URL, Target};
use crate::wire::{FromHelper, MAX_BODY};

const HOST_HTML: &str = include_str!("host.html");
const HOST_JS: &str = include_str!("host.js");

/// The resources of the pages the client made, by their numbers.
static PAGES: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
/// The requests that wait for the client, by their numbers.
static WAITING: Mutex<BTreeMap<u32, Waiting>> = Mutex::new(BTreeMap::new());
static NUMBERS: AtomicU32 = AtomicU32::new(0);
/// The browser, from when its host page is there.
static BROWSER: OnceLock<Browser> = OnceLock::new();

/// Where [`trace`] writes, when the client logs at info or finer.
static TRACE: OnceLock<Mutex<File>> = OnceLock::new();

pub(super) fn trace_into(path: &Path) {
    if let Ok(file) = File::create(path) {
        let _ = TRACE.set(Mutex::new(file));
    }
}

/// What a page asked for and what became of it: never a body, and no query of a URL.
pub(super) fn trace(line: impl FnOnce() -> String) {
    if let Some(file) = TRACE.get() {
        let line: String = line().chars().take(300).collect();
        let _ = writeln!(lock(file), "{line}");
    }
}

/// `url` as far as [`trace`] writes it.
pub(super) fn traced(url: &str) -> &str {
    if url.starts_with("data:") {
        return "data:";
    }
    url.split(['?', '#']).next().unwrap_or_default()
}

/// A reference that is kept as long as the process lives.
struct Browser(*mut cef_browser_t);
// SAFETY: a browser of the browser process may be used from any of its threads.
unsafe impl Send for Browser {}
// SAFETY: as above.
unsafe impl Sync for Browser {}

/// The reference to what lets a request go on once its answer is there.
struct Callback(*mut cef_callback_t);
// SAFETY: CEF's callbacks may be run and released on any thread.
unsafe impl Send for Callback {}

impl Callback {
    fn go_on(self) {
        // SAFETY: the object of the reference that this owns.
        if let Some(cont) = unsafe { self.0.as_ref() }.and_then(|it| it.cont) {
            // SAFETY: its function, run once.
            unsafe { cont(self.0) };
        }
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        // SAFETY: the reference that this owns.
        unsafe { release(self.0) };
    }
}

#[derive(Default)]
struct Answer {
    status: u16,
    body: Vec<u8>,
}

struct Waiting {
    answer: Arc<Mutex<Answer>>,
    callback: Callback,
}

/// What a request that is served asks for.
#[derive(Clone)]
enum Wanted {
    Nothing,
    File { resource: String, path: String },
    Callback { resource: String, name: String },
}

/// One request that is served.
struct Exchange {
    wanted: Wanted,
    number: u32,
    answer: Arc<Mutex<Answer>>,
    /// How much of the body CEF has read.
    read: AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An object for CEF: its functions, which start with the base, then what they work with.
#[repr(C)]
struct Counted<V, T> {
    functions: V,
    references: AtomicUsize,
    data: T,
}

/// Makes an object with `functions`, whose first field is made its base. The caller's is the one
/// reference.
///
/// # Safety
/// `V` is a structure of CEF that starts with a `cef_base_ref_counted_t`.
unsafe fn counted<V, T>(functions: V, data: T) -> *mut V {
    let mut object = Box::new(Counted {
        functions,
        references: AtomicUsize::new(1),
        data,
    });
    let base = cef_base_ref_counted_t {
        size: size_of::<V>(),
        add_ref: Some(add_ref::<V, T>),
        release: Some(drop_ref::<V, T>),
        has_one_ref: Some(has_one::<V, T>),
        has_at_least_one_ref: Some(has_any::<V, T>),
    };
    // SAFETY: the caller says that the structure starts with its base.
    unsafe {
        (&raw mut object.functions)
            .cast::<cef_base_ref_counted_t>()
            .write(base)
    };
    Box::into_raw(object).cast()
}

/// What the object that `this` is the start of works with.
///
/// # Safety
/// `this` came from [`counted`] with these types, and a reference to it is held.
unsafe fn data<'a, V, T>(this: *mut V) -> &'a T {
    // SAFETY: the caller says so.
    unsafe { &(*this.cast::<Counted<V, T>>()).data }
}

unsafe fn references<'a, V, T>(base: *mut cef_base_ref_counted_t) -> &'a AtomicUsize {
    // SAFETY: CEF calls these with the pointer that `counted` gave, which is the start of the object.
    unsafe { &(*base.cast::<Counted<V, T>>()).references }
}

unsafe extern "C" fn add_ref<V, T>(base: *mut cef_base_ref_counted_t) {
    // SAFETY: CEF holds a reference while it calls.
    unsafe { references::<V, T>(base) }.fetch_add(1, Ordering::Relaxed);
}

unsafe extern "C" fn drop_ref<V, T>(base: *mut cef_base_ref_counted_t) -> c_int {
    // SAFETY: CEF holds the reference that it gives back.
    if unsafe { references::<V, T>(base) }.fetch_sub(1, Ordering::Release) != 1 {
        return 0;
    }
    fence(Ordering::Acquire);
    // SAFETY: the last reference, so nothing else reaches the object, which `counted` boxed.
    drop(unsafe { Box::from_raw(base.cast::<Counted<V, T>>()) });
    1
}

unsafe extern "C" fn has_one<V, T>(base: *mut cef_base_ref_counted_t) -> c_int {
    // SAFETY: as in `add_ref`.
    c_int::from(unsafe { references::<V, T>(base) }.load(Ordering::Acquire) == 1)
}

unsafe extern "C" fn has_any<V, T>(base: *mut cef_base_ref_counted_t) -> c_int {
    // SAFETY: as in `add_ref`.
    c_int::from(unsafe { references::<V, T>(base) }.load(Ordering::Acquire) >= 1)
}

/// The text of a string of CEF that stays CEF's.
///
/// # Safety
/// `text` is null or a string of CEF.
pub(super) unsafe fn borrowed(text: *const cef_string_t) -> String {
    // SAFETY: the caller says so.
    let Some(text) = (unsafe { text.as_ref() }) else {
        return String::new();
    };
    if text.str_.is_null() {
        return String::new();
    }
    // SAFETY: the string has this length.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text.str_.cast(), text.length) })
}

/// The text of a string that CEF gives away, which is freed.
///
/// # Safety
/// `text` is null or a string that the caller owns.
pub(super) unsafe fn owned(text: cef_string_userfree_t) -> String {
    // SAFETY: the caller says what it is.
    let out = unsafe { borrowed(text) };
    if !text.is_null() {
        // SAFETY: CEF's own way to free it, once.
        unsafe { (api().free_string)(text) };
    }
    out
}

/// Gives `text` to `with` as a string of CEF, which lives for the call.
fn with_string(text: &str, with: impl FnOnce(&cef_string_t)) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    with(&sys::string(&mut wide));
}

/// Runs `code` in the host page.
pub(super) fn run(code: &str) {
    let Some(browser) = BROWSER.get() else {
        return;
    };
    // SAFETY: the browser that `host_loaded` kept, and its own function.
    let frame = unsafe {
        let get = browser.0.as_ref().and_then(|it| it.get_main_frame);
        get.map_or(std::ptr::null_mut(), |get| get(browser.0))
    };
    // SAFETY: a frame with a reference of ours, or null.
    let execute = unsafe { frame.as_ref() }.and_then(|it| it.execute_java_script);
    if let Some(execute) = execute {
        with_string(code, |code| {
            with_string(HOST_URL, |url| {
                // SAFETY: the function of that frame, with strings that live until it returns.
                unsafe { execute(frame, code, url, 1) };
            });
        });
    }
    // SAFETY: the reference that came with the frame.
    unsafe { release(frame) };
}

/// A string of JavaScript that says `text`.
fn quoted(text: &str) -> String {
    // A JSON string is one of JavaScript.
    serde_json::Value::from(text).to_string()
}

/// The browser, from when its host page is there.
pub(super) fn browser() -> Option<*mut cef_browser_t> {
    BROWSER.get().map(|it| it.0)
}

/// Keeps the browser, whose host page is there. The reference stays.
///
/// # Safety
/// `browser` is a browser with a reference that the caller gives up.
pub(super) unsafe fn host_loaded(browser: *mut cef_browser_t) {
    if BROWSER.set(Browser(browser)).is_err() {
        // SAFETY: the reference is one too many.
        unsafe { release(browser) };
    }
}

/// Puts the page of a resource into a frame of the host page.
pub(super) fn create(page: u32, resource: &str, path: &str) {
    lock(&PAGES).insert(page, resource.to_owned());
    let url = quoted(&serve::url(resource, path));
    run(&format!("sixm.create({page}, {url})"));
}

pub(super) fn destroy(page: u32) {
    lock(&PAGES).remove(&page);
    run(&format!("sixm.destroy({page})"));
}

/// Hands a message of its script to a page.
pub(super) fn send(page: u32, envelope: &[u8]) {
    let envelope = quoted(&String::from_utf8_lossy(envelope));
    run(&format!("sixm.send({page}, {envelope})"));
}

/// The page whose URL is `url`, if the client made one for it.
pub(super) fn page_at(url: &str) -> Option<u32> {
    let Target::File { resource, .. } = serve::target(url) else {
        return None;
    };
    page_of(resource)
}

fn page_of(resource: &str) -> Option<u32> {
    let pages = lock(&PAGES);
    let mut pages = pages.iter();
    pages.find(|(_, it)| *it == resource).map(|(page, _)| *page)
}

/// A piece of the file that a request asked for.
pub(super) fn file_arrived(number: u32, found: bool, more: bool, piece: &[u8]) {
    let mut waiting = lock(&WAITING);
    let Some(it) = waiting.get(&number) else {
        return;
    };
    lock(&it.answer).body.extend_from_slice(piece);
    if more {
        return;
    }
    lock(&it.answer).status = if found { 200 } else { 404 };
    trace(|| format!("{number}: the client has the file: {found}"));
    let done = waiting.remove(&number);
    drop(waiting);
    if let Some(done) = done {
        done.callback.go_on();
    }
}

/// The answer of a script to the callback with this number.
pub(super) fn reply_arrived(number: u32, body: Vec<u8>) {
    let Some(done) = lock(&WAITING).remove(&number) else {
        return;
    };
    trace(|| format!("{number}: the client replied"));
    *lock(&done.answer) = Answer { status: 200, body };
    done.callback.go_on();
}

/// What CEF asks for the requests that come without a browser, such as those of service workers: the
/// same rule.
pub(super) unsafe extern "C" fn for_request_without_browser(
    _: *mut cef_request_context_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    request: *mut cef_request_t,
    is_navigation: c_int,
    is_download: c_int,
    initiator: *const cef_string_t,
    disable_default_handling: *mut c_int,
) -> *mut cef_resource_request_handler_t {
    // SAFETY: the same arguments, and `for_request` does not read its first one.
    unsafe {
        for_request(
            std::ptr::null_mut(),
            browser,
            frame,
            request,
            is_navigation,
            is_download,
            initiator,
            disable_default_handling,
        )
    }
}

/// The URL of `request`.
///
/// # Safety
/// `request` is a request of CEF, or null.
pub(super) unsafe fn url_of(request: *mut cef_request_t) -> String {
    // SAFETY: the caller says what it is, and the function takes it.
    unsafe {
        let get = request.as_ref().and_then(|it| it.get_url);
        owned(get.map_or(std::ptr::null_mut(), |get| get(request)))
    }
}

/// What CEF asks for the requests of a browser.
pub(super) unsafe extern "C" fn for_request(
    _: *mut cef_request_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    request: *mut cef_request_t,
    is_navigation: c_int,
    _is_download: c_int,
    initiator: *const cef_string_t,
    disable_default_handling: *mut c_int,
) -> *mut cef_resource_request_handler_t {
    // SAFETY: CEF passes a request or nothing.
    let url = unsafe { url_of(request) };
    // Chromium names no initiator for any navigation (`WillCreateURLLoaderFactory`). The referrer says
    // who asks: a document can leave it out, but cannot name another.
    // SAFETY: CEF passes a string and a request or nothing, and the function takes the request.
    let asker = unsafe {
        if is_navigation != 0 {
            let get = request.as_ref().and_then(|it| it.get_referrer_url);
            owned(get.map_or(std::ptr::null_mut(), |get| get(request)))
        } else {
            borrowed(initiator)
        }
    };
    let decided = serve::decide(&url, &asker, is_navigation != 0);
    trace(|| {
        // SAFETY: CEF passes a request or nothing, and the function takes it.
        let method = unsafe {
            let get = request.as_ref().and_then(|it| it.get_method);
            owned(get.map_or(std::ptr::null_mut(), |get| get(request)))
        };
        let url = traced(&url);
        let asker = traced(&asker);
        format!("{method} {url} navigation {is_navigation} from `{asker}`: {decided:?}")
    });
    let wanted = match decided {
        // Chromium loads it itself.
        Target::Pass => None,
        Target::Abort => Some(None),
        Target::NotFound => Some(Some(Wanted::Nothing)),
        Target::File { resource, path } => Some(Some(Wanted::File {
            resource: resource.to_owned(),
            path,
        })),
        Target::Callback { resource, name } => Some(Some(Wanted::Callback {
            resource: resource.to_owned(),
            name,
        })),
    };
    // SAFETY: the references that came with the call, and a place for one number or nothing.
    unsafe {
        release(browser);
        release(frame);
        release(request);
        if let (Some(_), Some(disable)) = (&wanted, disable_default_handling.as_mut()) {
            // Without a handler of ours the request is now cancelled: nothing reaches a socket.
            *disable = 1;
        }
    }
    let Some(Some(wanted)) = wanted else {
        return std::ptr::null_mut();
    };
    // SAFETY: zero is a valid value: null functions, which CEF takes as not there.
    let mut functions: cef_resource_request_handler_t = unsafe { std::mem::zeroed() };
    functions.get_resource_handler = Some(resource_handler);
    // SAFETY: a structure of CEF.
    unsafe { counted(functions, wanted) }
}

unsafe extern "C" fn resource_handler(
    this: *mut cef_resource_request_handler_t,
    browser: *mut cef_browser_t,
    frame: *mut cef_frame_t,
    request: *mut cef_request_t,
) -> *mut cef_resource_handler_t {
    // SAFETY: the references that came with the call.
    unsafe {
        release(browser);
        release(frame);
        release(request);
    }
    // SAFETY: CEF calls this on the object that `for_request` made with these types.
    let wanted = unsafe { data::<cef_resource_request_handler_t, Wanted>(this) };
    let exchange = Exchange {
        wanted: wanted.clone(),
        number: NUMBERS.fetch_add(1, Ordering::Relaxed),
        answer: Arc::default(),
        read: AtomicUsize::new(0),
    };
    // SAFETY: zero is a valid value, as above.
    let mut functions: cef_resource_handler_t = unsafe { std::mem::zeroed() };
    functions.open = Some(open);
    functions.get_response_headers = Some(headers);
    functions.read = Some(read);
    functions.cancel = Some(cancel);
    // SAFETY: a structure of CEF.
    unsafe { counted(functions, exchange) }
}

/// The exchange of a resource handler.
///
/// # Safety
/// `this` is the handler that CEF calls.
unsafe fn exchange<'a>(this: *mut cef_resource_handler_t) -> &'a Exchange {
    // SAFETY: `resource_handler` made it with these types.
    unsafe { data::<cef_resource_handler_t, Exchange>(this) }
}

unsafe extern "C" fn open(
    this: *mut cef_resource_handler_t,
    request: *mut cef_request_t,
    handle_request: *mut c_int,
    callback: *mut cef_callback_t,
) -> c_int {
    let callback = Callback(callback);
    // SAFETY: CEF calls this on its handler.
    let exchange = unsafe { exchange(this) };
    // SAFETY: the request of the call.
    let asked = unsafe { question(exchange, request) };
    // SAFETY: the reference that came with the call.
    unsafe { release(request) };
    let number = exchange.number;
    let at_once = match asked {
        Err(answer) => {
            let status = answer.status;
            trace(|| format!("{number}: answered at once with {status}"));
            *lock(&exchange.answer) = answer;
            true
        }
        Ok((message, body)) => {
            let bytes = body.len();
            trace(|| format!("{number}: asks the client, {bytes} bytes: {message:?}"));
            let waiting = Waiting {
                answer: Arc::clone(&exchange.answer),
                callback,
            };
            // Before the client hears of it: its answer may be there at once.
            lock(&WAITING).insert(exchange.number, waiting);
            say_with(&message, &body);
            false
        }
    };
    // SAFETY: CEF passes a place for one number or nothing.
    if let Some(handle_request) = unsafe { handle_request.as_mut() } {
        *handle_request = c_int::from(at_once);
    }
    1
}

/// What the client is asked for `exchange`, or the answer that needs no client.
///
/// # Safety
/// `request` is the request of it, or null.
unsafe fn question(
    exchange: &Exchange,
    request: *mut cef_request_t,
) -> Result<(FromHelper, Vec<u8>), Answer> {
    let not_found = || Answer {
        status: 404,
        body: Vec::new(),
    };
    let number = exchange.number;
    match &exchange.wanted {
        Wanted::File { resource, path } if resource == "app" => {
            let file = match path.as_str() {
                "host.html" => HOST_HTML,
                "host.js" => HOST_JS,
                _ => return Err(not_found()),
            };
            Err(Answer {
                status: 200,
                body: file.as_bytes().to_vec(),
            })
        }
        Wanted::File { resource, path } => {
            // The client ends a helper that asks for a longer path.
            let page = page_of(resource).filter(|_| path.len() <= MOST_TEXT);
            let page = page.ok_or_else(not_found)?;
            let path = path.clone();
            let message = FromHelper::File {
                request: number,
                page,
                path,
            };
            Ok((message, Vec::new()))
        }
        Wanted::Callback { resource, name } => {
            // SAFETY: CEF passes a request or nothing, and its functions take it.
            let method = unsafe {
                let get = request.as_ref().and_then(|it| it.get_method);
                owned(get.map_or(std::ptr::null_mut(), |get| get(request)))
            };
            let page = page_of(resource).filter(|_| method == "POST" && name.len() <= MOST_TEXT);
            let page = page.ok_or_else(not_found)?;
            let name = name.clone();
            let message = FromHelper::Callback {
                request: number,
                page,
                name,
            };
            // SAFETY: the request of the call.
            Ok((message, unsafe { posted(request) }))
        }
        Wanted::Nothing => Err(not_found()),
    }
}

/// The body of `request`, as far as one frame of the channel carries it: the client refuses what is
/// far shorter.
///
/// # Safety
/// `request` is a request of CEF, or null.
unsafe fn posted(request: *mut cef_request_t) -> Vec<u8> {
    let mut body = Vec::new();
    // SAFETY: the caller says what it is.
    let data = unsafe {
        let get = request.as_ref().and_then(|it| it.get_post_data);
        get.map_or(std::ptr::null_mut(), |get| get(request))
    };
    // SAFETY: post data with a reference of ours, or null.
    let Some(functions) = (unsafe { data.as_ref() }) else {
        return body;
    };
    if let (Some(count), Some(get)) = (functions.get_element_count, functions.get_elements) {
        // SAFETY: the functions of that object.
        let mut count = unsafe { count(data) };
        let mut elements = vec![std::ptr::null_mut(); count];
        // SAFETY: as many places as `count` says.
        unsafe { get(data, &mut count, elements.as_mut_ptr()) };
        for element in elements.into_iter().take(count) {
            // SAFETY: an element with a reference of ours, or null.
            if let Some(it) = unsafe { element.as_ref() }
                && let (Some(kind), Some(length), Some(bytes)) =
                    (it.get_type, it.get_bytes_count, it.get_bytes)
                // SAFETY: the function of that element.
                && unsafe { kind(element) } == cef_postdataelement_type_t::PDE_TYPE_BYTES
            {
                // SAFETY: as above.
                let length = unsafe { length(element) }.min(MAX_BODY - body.len());
                let start = body.len();
                body.resize(start + length, 0);
                // SAFETY: room for `length` bytes.
                let copied = unsafe { bytes(element, length, body[start..].as_mut_ptr().cast()) };
                body.truncate(start + copied.min(length));
            }
            // SAFETY: the reference of the element.
            unsafe { release(element) };
        }
    }
    // SAFETY: the reference of the post data.
    unsafe { release(data) };
    body
}

unsafe extern "C" fn headers(
    this: *mut cef_resource_handler_t,
    response: *mut cef_response_t,
    length: *mut i64,
    _redirect: *mut cef_string_t,
) {
    // SAFETY: CEF calls this on its handler.
    let exchange = unsafe { exchange(this) };
    let answer = lock(&exchange.answer);
    let (kind, policy) = match &exchange.wanted {
        Wanted::File { resource, path } if resource == "app" => {
            (serve::content_type(path), serve::HOST_POLICY)
        }
        Wanted::File { path, .. } => (serve::content_type(path), serve::PAGE_POLICY),
        Wanted::Callback { .. } => ("application/json", serve::PAGE_POLICY),
        Wanted::Nothing => ("text/plain", serve::PAGE_POLICY),
    };
    // SAFETY: CEF passes a response or nothing, and its functions take it.
    if let Some(it) = unsafe { response.as_ref() } {
        if let Some(set) = it.set_status {
            // SAFETY: a function of that response.
            unsafe { set(response, c_int::from(answer.status)) };
        }
        if let Some(set) = it.set_mime_type {
            // SAFETY: as above, with a string that lives until it returns.
            with_string(kind, |kind| unsafe { set(response, kind) });
        }
        if let Some(set) = it.set_charset {
            // SAFETY: as above.
            with_string("utf-8", |charset| unsafe { set(response, charset) });
        }
        if let Some(set) = it.set_header_by_name {
            for (name, value) in [
                ("Cache-Control", serve::CACHE_CONTROL),
                ("Content-Security-Policy", policy),
            ] {
                with_string(name, |name| {
                    // SAFETY: as above.
                    with_string(value, |value| unsafe { set(response, name, value, 1) });
                });
            }
        }
    }
    // SAFETY: CEF passes a place for the length or nothing, and the reference of the response.
    unsafe {
        if let Some(length) = length.as_mut() {
            *length = i64::try_from(answer.body.len()).unwrap_or(-1);
        }
        release(response);
    }
}

unsafe extern "C" fn read(
    this: *mut cef_resource_handler_t,
    out: *mut c_void,
    most: c_int,
    done: *mut c_int,
    callback: *mut cef_resource_read_callback_t,
) -> c_int {
    // SAFETY: CEF calls this on its handler.
    let exchange = unsafe { exchange(this) };
    let answer = lock(&exchange.answer);
    let start = exchange.read.load(Ordering::Relaxed).min(answer.body.len());
    let count = usize::try_from(most)
        .unwrap_or(0)
        .min(answer.body.len() - start);
    if !out.is_null() {
        // SAFETY: CEF gives room for `most` bytes, and `count` is no more.
        unsafe {
            std::ptr::copy_nonoverlapping(answer.body[start..].as_ptr(), out.cast(), count);
        }
    }
    exchange.read.store(start + count, Ordering::Relaxed);
    // SAFETY: CEF passes a place for one number or nothing, and the reference of the callback.
    unsafe {
        if let Some(done) = done.as_mut() {
            *done = c_int::try_from(count).unwrap_or(0);
        }
        release(callback);
    }
    c_int::from(count > 0)
}

unsafe extern "C" fn cancel(this: *mut cef_resource_handler_t) {
    // SAFETY: CEF calls this on its handler.
    let exchange = unsafe { exchange(this) };
    let number = exchange.number;
    trace(|| format!("{number}: cancelled"));
    drop(lock(&WAITING).remove(&number));
}
