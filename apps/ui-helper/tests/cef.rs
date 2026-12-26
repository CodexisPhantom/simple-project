//! The real CEF, without a window: the bundle is installed as the launcher does it, the game's side
//! starts the helper, and what runs is looked at. It needs `SIXM_CEF_BUNDLE`, the zip that
//! `cargo xtask cef-bundle` made, and is skipped without it, except on CI.
#![cfg(windows)]

#[path = "../../../crates/adapters/ui-cef/tests/d3d/mod.rs"]
mod d3d;

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpListener, UdpSocket};
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tracing_subscriber::filter::LevelFilter;

use sixm_layers::FileDigest;
use sixm_layers::manifest::Artifact;
use sixm_telemetry::VirtualClock;
use sixm_ui::{
    CallbackName, CssRect, CssSize, MouseButton, PageDescriptor, PageId, Point, UiBackend as _,
    UiConfig, UiEvent, UiInput,
};
use sixm_ui_cef::launch::BundleLauncher;
use sixm_ui_cef::wire::{self, FromHelper, PROTOCOL, ToHelper};
use sixm_ui_cef::{CefBackend, Files, check_install, oldest_version};
use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsTokenRestricted,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};

/// How long the runner may take for a step. A first start of CEF there takes seconds.
const PATIENCE: Duration = Duration::from_secs(90);
/// The integrity levels of Windows: nothing, low, and that of the programs of a user.
const UNTRUSTED: u32 = 0;
const LOW: u32 = 0x1000;
const MEDIUM: u32 = 0x2000;

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        // Chromium's processes may hold files for a moment after their end.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Installs the zip of `cargo xtask cef-bundle` as the launcher does.
fn install(zip: &Path, data: &Path) {
    let version = oldest_version();
    let artifact = Artifact {
        version: version.clone(),
        file: format!("sixm-cef-{version}.zip"),
        sha256: FileDigest::of_file(zip).unwrap(),
        size: fs::metadata(zip).unwrap().len(),
        min_layer: None,
        tested_layers: Vec::new(),
    };
    let build = semver::Version::new(0, 1, 0);
    sixm_layers::cef::install(zip, &artifact, &build, &data.join("cef")).unwrap();
}

/// The logs of the helper, printed when the test fails: a run on CI takes long, so it says what it
/// can.
struct Logs(PathBuf);

impl Drop for Logs {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        for name in ["requests.log", "cef.log"] {
            let text = fs::read_to_string(self.0.join("logs").join(name)).unwrap_or_default();
            let lines: Vec<_> = text.lines().collect();
            println!("--- {name}, the last of {} lines", lines.len());
            for line in &lines[lines.len().saturating_sub(300)..] {
                println!("{line}");
            }
        }
    }
}

struct NoFiles;

impl Files for NoFiles {
    fn read(&self, _: &str, _: &str) -> Option<Vec<u8>> {
        None
    }
}

/// One process of the helper's program.
struct Seen {
    id: u32,
    /// `--type` of its command line, empty for the browser process.
    kind: String,
    integrity: u32,
    is_restricted: bool,
}

fn open(access: u32, id: u32) -> Option<OwnedHandle> {
    // SAFETY: asks for a process by its number.
    let handle = unsafe { OpenProcess(access, 0, id) };
    // SAFETY: a new handle that nothing else closes.
    (handle != 0).then(|| unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
}

fn image(process: &OwnedHandle) -> Option<PathBuf> {
    let mut text = [0u16; 1024];
    let mut length = text.len() as u32;
    // SAFETY: the buffer is as long as `length` says.
    let found = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle() as HANDLE,
            0,
            text.as_mut_ptr(),
            &mut length,
        )
    };
    (found != 0).then(|| std::ffi::OsString::from_wide(&text[..length as usize]).into())
}

fn command_line(process: &OwnedHandle) -> String {
    // `ProcessCommandLineInformation`: a `UNICODE_STRING` with its text behind it.
    let mut buffer = vec![0u64; 8 * 1024];
    let mut needed = 0;
    // SAFETY: the buffer is as long as it says, and aligned for what comes.
    let status = unsafe {
        NtQueryInformationProcess(
            process.as_raw_handle() as HANDLE,
            60,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut needed,
        )
    };
    assert!(status >= 0, "the command line cannot be read: {status:#x}");
    let length = (buffer[0] & 0xffff) as usize / 2;
    let start = buffer[1] as usize as *const u16;
    // SAFETY: the string points into the buffer and has this length.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(start, length) })
}

/// The integrity level of the token of `process`, and whether it is restricted.
fn token(process: &OwnedHandle) -> (u32, bool) {
    let mut token: HANDLE = 0;
    // SAFETY: an open process.
    let opened =
        unsafe { OpenProcessToken(process.as_raw_handle() as HANDLE, TOKEN_QUERY, &mut token) };
    assert!(opened != 0, "{}", io::Error::last_os_error());
    // SAFETY: a new handle that nothing else closes.
    let owned = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let mut label = vec![0u64; 32];
    let mut length = 0;
    // SAFETY: the buffer is as long as it says, and aligned for a pointer.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            label.as_mut_ptr().cast(),
            (label.len() * 8) as u32,
            &mut length,
        )
    };
    assert!(read != 0, "{}", io::Error::last_os_error());
    // SAFETY: the call filled the buffer with this structure, whose SID has at least one part.
    let level = unsafe {
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
        *GetSidSubAuthority(sid, last)
    };
    // SAFETY: an open token.
    let restricted = unsafe { IsTokenRestricted(token) } != 0;
    drop(owned);
    (level, restricted)
}

/// Every process whose program is `program`.
fn processes(program: &Path) -> Vec<Seen> {
    // SAFETY: a snapshot of the processes.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert!(snapshot != -1, "{}", io::Error::last_os_error());
    // SAFETY: a new handle that nothing else closes.
    let owned = unsafe { OwnedHandle::from_raw_handle(snapshot as RawHandle) };
    // SAFETY: zero is a valid value.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut seen = Vec::new();
    // SAFETY: the entry has its size.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    let program = program.canonicalize().unwrap();
    while more {
        let id = entry.th32ProcessID;
        if let Some(process) = open(PROCESS_QUERY_LIMITED_INFORMATION, id)
            && image(&process)
                .and_then(|it| it.canonicalize().ok())
                .as_ref()
                == Some(&program)
        {
            let command = command_line(&process);
            let kind = command
                .split_whitespace()
                .find_map(|it| it.strip_prefix("--type="));
            let (integrity, is_restricted) = token(&process);
            seen.push(Seen {
                id,
                kind: kind.unwrap_or_default().to_owned(),
                integrity,
                is_restricted,
            });
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    drop(owned);
    seen
}

/// Looks until `ready` says yes.
fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(it) = ready() {
            return it;
        }
        assert!(Instant::now() < end, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until nothing of the last helper runs: the next one has the same folder of files.
fn gone(program: &Path) {
    wait_for("the end of all processes", || {
        processes(program).is_empty().then_some(())
    });
}

/// The next events, without those of a picture that was painted on the CPU: a machine without a
/// graphics card has them at any time. They are printed.
fn next(backend: &mut CefBackend) -> Vec<UiEvent> {
    wait_for("an event", || {
        let mut events = Vec::new();
        backend.drain_events(&mut events).unwrap();
        let all = events.len();
        events.retain(|it| !matches!(it, UiEvent::CpuPaintDropped { .. }));
        if events.len() < all {
            println!("{} pictures painted on the CPU", all - events.len());
        }
        (!events.is_empty()).then_some(events)
    })
}

/// The game's side starts the helper, and the processes of CEF are what ui.md says.
fn runs_in_the_sandbox(data: &Path, program: &Path) {
    // A handle of the game that any child would inherit, but for the list of handles.
    let (mut reader, writer) = io::pipe().unwrap();
    // SAFETY: a handle that is open.
    let marked = unsafe {
        SetHandleInformation(
            writer.as_raw_handle() as HANDLE,
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    assert!(marked != 0, "{}", io::Error::last_os_error());

    let launcher = BundleLauncher::new(data.to_owned());
    // Time stands still for the backend: the runner may be slow.
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut backend = CefBackend::new(Arc::new(launcher), Arc::new(NoFiles), || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(
        next(&mut backend),
        [UiEvent::PageLoaded { page: PageId::HOST }]
    );

    // Nobody but us has the writing end, so without it there is an end at once.
    drop(writer);
    let (read, was_read) = mpsc::channel();
    std::thread::spawn(move || read.send(reader.read(&mut [0; 1]).unwrap()));
    let read = was_read.recv_timeout(Duration::from_secs(5));
    assert_eq!(read, Ok(0), "the helper has a handle of the game");

    let seen = wait_for("a renderer and a GPU process", || {
        let seen = processes(program);
        let has = |kind: &str| seen.iter().any(|it| it.kind == kind);
        (has("renderer") && has("gpu-process")).then_some(seen)
    });
    for process in &seen {
        println!(
            "process {} `{}`: integrity {:#x}, restricted {}",
            process.id, process.kind, process.integrity, process.is_restricted
        );
        match process.kind.as_str() {
            "renderer" => {
                assert_eq!(process.integrity, UNTRUSTED);
                assert!(process.is_restricted);
            }
            "gpu-process" => assert!(process.integrity <= LOW),
            // The browser process is not sandboxed, and the docs say so.
            "" => assert!(process.integrity >= MEDIUM),
            _ => {}
        }
    }

    // Killed from outside: the game hears of it, and nothing of the helper stays.
    let browser = seen.iter().find(|it| it.kind.is_empty()).unwrap();
    let handle = open(PROCESS_TERMINATE, browser.id).unwrap();
    // SAFETY: a process of this test.
    assert!(unsafe { TerminateProcess(handle.as_raw_handle() as HANDLE, 1) } != 0);
    let gone = next(&mut backend);
    assert_eq!(gone, [UiEvent::Crashed { page: PageId::HOST }]);
    wait_for("the end of all processes", || {
        processes(program).is_empty().then_some(())
    });
}

/// What the three kinds of worker try, and tell the page.
const WORKER: &str = r#"'use strict';
const fetched = url =>
  fetch(url).then(it => (it.ok ? 'loaded' : 'status ' + it.status), () => 'refused');
const tried = async () => ({
  web: await fetched('https://example.com/'),
  other: await fetched('https://menu.sixm/data.json'),
});
if (self.registration) {
  self.onmessage = event => tried().then(it => event.ports[0].postMessage(it));
} else if ('onconnect' in self) {
  self.onconnect = event => tried().then(it => event.ports[0].postMessage(it));
} else {
  tried().then(it => self.postMessage(it));
}
"#;

/// What goes past the request handler if nothing else stops it: hints of the document, and WebRTC.
/// Each address is one that the test listens on.
const REACH: &str = r#"'use strict';
for (const host of HOSTS) {
  for (const rel of ['preconnect', 'dns-prefetch', 'prefetch']) {
    const link = document.createElement('link');
    link.rel = rel;
    link.href = 'http://' + host + ':TCP/';
    document.head.append(link);
  }
}
(async () => {
  const peer = new RTCPeerConnection({
    iceServers: HOSTS.flatMap(host => [
      { urls: 'stun:' + host + ':UDP' },
      { urls: 'turn:' + host + ':TCP?transport=tcp', username: 'a', credential: 'a' },
    ]),
  });
  peer.createDataChannel('a');
  await peer.setLocalDescription(await peer.createOffer());
})();
const worker = start =>
  new Promise(done => {
    setTimeout(() => done('none'), 10000);
    try {
      start(done);
    } catch {
      done('none');
    }
  });
(async () => {
  const dedicated = await worker(done => {
    const it = new Worker('worker.js');
    it.onmessage = event => done(event.data);
    it.onerror = () => done('none');
  });
  const shared = await worker(done => {
    const it = new SharedWorker('worker.js');
    it.port.onmessage = event => done(event.data);
    it.onerror = () => done('none');
  });
  const service = await worker(done => {
    navigator.serviceWorker
      .register('worker.js')
      .then(() => navigator.serviceWorker.ready)
      .then(it => {
        const channel = new MessageChannel();
        channel.port1.onmessage = event => done(event.data);
        it.active.postMessage(null, [channel.port2]);
      })
      .catch(() => done('none'));
  });
  fetch('/__callback/workers', {
    method: 'POST',
    body: JSON.stringify({ dedicated, shared, service }),
  });
})();
"#;

/// A page that says what it finds from last time, and then stores it.
const STORE: &str = r#"'use strict';
const kept = localStorage.getItem('kept');
localStorage.setItem('kept', 'sixm-kept-marker');
fetch('/__callback/kept', { method: 'POST', body: JSON.stringify({ kept }) });
"#;

/// What the page of `hud` tries to reach, and tells its script.
const PROBE: &str = r#"'use strict';
const call = (name, body) =>
  fetch('/__callback/' + name, { method: 'POST', body: JSON.stringify(body) }).then(it => it.json());
const fetched = url =>
  fetch(url).then(it => (it.ok ? 'loaded' : 'status ' + it.status), () => 'refused');
const shown = url => new Promise(done => {
  const image = new Image();
  image.onload = () => done('loaded');
  image.onerror = () => done('refused');
  image.src = url;
});
const socket = url => new Promise(done => {
  try {
    const it = new WebSocket(url);
    it.onopen = () => done('loaded');
    it.onerror = () => done('refused');
  } catch {
    done('refused');
  }
});
window.addEventListener('message', event =>
  call('heard', { from: event.origin, message: event.data }));
(async () => {
  const reply = await call('report', {
    own: await fetched('data.json'),
    undeclared: await fetched('server.lua'),
    web: await fetched('https://example.com/'),
    socket: await socket('wss://example.com/'),
    disk: await fetched('file:///C:/Windows/win.ini'),
    other: await fetched('https://menu.sixm/data.json'),
    picture: await shown('https://menu.sixm/data.json'),
  });
  await call('replied', reply);
  await call('window', { opened: window.open('https://example.com/') !== null });
  // No policy of the page stops these: the helper has to.
  location.href = 'https://example.com/';
  setTimeout(() => (location.href = 'https://menu.sixm/index.html'), 500);
})();
"#;

/// A page with a text field at its left top, which says what reaches it.
const FORM: &str = r#"'use strict';
const say = (name, body) => fetch('/__callback/' + name, { method: 'POST', body: JSON.stringify(body) });
const field = document.createElement('input');
Object.assign(field.style, { position: 'fixed', left: '0', top: '0', width: '200px', height: '40px' });
document.body.append(field);
addEventListener('click', event => say('clicked', { x: event.clientX, y: event.clientY }));
field.addEventListener('keydown', event => {
  if (event.key === 'Enter') say('typed', { value: field.value });
  // The page hangs, and takes its renderer with it.
  if (event.key === 'F2') for (;;);
});
addEventListener('resize', () => say('resized', { w: innerWidth, h: innerHeight, s: devicePixelRatio }));
"#;

/// A red page that turns blue at the first message.
const PAINT: &str = r#"'use strict';
document.body.style.background = 'rgb(255, 0, 0)';
addEventListener('message', () => (document.body.style.background = 'rgb(0, 0, 255)'));
"#;

/// The files of the resources.
#[derive(Default)]
struct Packages {
    /// [`REACH`] with the addresses the test listens on.
    reach: String,
}

impl Files for Packages {
    fn read(&self, resource: &str, path: &str) -> Option<Vec<u8>> {
        let file = match (resource, path) {
            (_, "index.html") => {
                "<!doctype html><meta charset=utf-8><body><script src=app.js></script>"
            }
            ("hud", "app.js") => PROBE,
            ("reach", "app.js") => &self.reach,
            (_, "worker.js") => WORKER,
            ("store", "app.js") => STORE,
            ("thief", "app.js") => {
                "window.name = 'p1'; fetch('/__callback/named', { method: 'POST', body: '1' });"
            }
            ("form", "app.js") => FORM,
            ("paint", "app.js") => PAINT,
            // Says so each time it is loaded.
            ("menu", "app.js") => "fetch('/__callback/here', { method: 'POST', body: '1' });",
            (_, "data.json") => "{}",
            _ => return None,
        };
        Some(file.into())
    }
}

fn page_of(resource: &str, callbacks: &[&str]) -> PageDescriptor {
    let files = ["app.js", "data.json", "worker.js"]
        .map(str::to_owned)
        .to_vec();
    let callbacks = callbacks.iter().map(|it| CallbackName::new(*it).unwrap());
    PageDescriptor::new(resource, "index.html", files, callbacks.collect(), false).unwrap()
}

/// Every question of this name among `events`: the page that asked, its number and what it said.
fn asked<'a>(events: &'a [UiEvent], wanted: &str) -> Vec<(PageId, u32, &'a str)> {
    let asked = events.iter().filter_map(|event| match event {
        UiEvent::Callback {
            page,
            seq,
            name,
            payload,
        } if name.as_str() == wanted => {
            let said = std::str::from_utf8(payload.as_bytes()).unwrap();
            Some((*page, *seq, said))
        }
        _ => None,
    });
    asked.collect()
}

/// Looks until there is a question of this name.
fn question(
    backend: &mut CefBackend,
    seen: &mut Vec<UiEvent>,
    name: &str,
) -> (PageId, u32, String) {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(&(page, seq, said)) = asked(seen, name).first() {
            return (page, seq, said.to_owned());
        }
        assert!(Instant::now() < end, "no `{name}` among {seen:?}");
        backend.drain_events(seen).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The pages of two resources come from memory, reach what is their own and nothing else, and talk
/// with their scripts.
fn serves_the_pages_of_resources(data: &Path) {
    let launcher = BundleLauncher::new(data.to_owned());
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut backend = CefBackend::new(
        Arc::new(launcher),
        Arc::new(Packages::default()),
        || Some(0),
        clock,
    );
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(
        next(&mut backend),
        [UiEvent::PageLoaded { page: PageId::HOST }]
    );
    let (hud, menu) = (PageId::new(1), PageId::new(2));
    backend
        .create_page(menu, &page_of("menu", &["here"]))
        .unwrap();
    let mut seen = Vec::new();
    let (from, ..) = question(&mut backend, &mut seen, "here");
    assert_eq!(from, menu);
    let callbacks = ["report", "replied", "heard", "window"];
    backend
        .create_page(hud, &page_of("hud", &callbacks))
        .unwrap();
    // Before its page is there: the message waits for it.
    backend
        .send_message(hud, br#"{"kind":"send","payload":[1,"two"]}"#)
        .unwrap();

    let (from, seq, said) = question(&mut backend, &mut seen, "report");
    assert_eq!(from, hud);
    assert_eq!(
        said,
        r#"{"own":"loaded","undeclared":"status 404","web":"refused","socket":"refused","disk":"refused","other":"refused","picture":"refused"}"#
    );

    let (_, heard, said) = question(&mut backend, &mut seen, "heard");
    assert_eq!(
        said,
        r#"{"from":"https://app.sixm","message":{"kind":"send","payload":[1,"two"]}}"#
    );
    backend.reply(hud, heard, b"null").unwrap();

    backend.reply(hud, seq, br#"{"ok":true}"#).unwrap();
    let (_, seq, said) = question(&mut backend, &mut seen, "replied");
    assert_eq!(said, r#"{"ok":true}"#);
    backend.reply(hud, seq, b"null").unwrap();

    let (_, seq, said) = question(&mut backend, &mut seen, "window");
    assert_eq!(said, r#"{"opened":false}"#);
    backend.reply(hud, seq, b"null").unwrap();

    // The page now tries to leave: for the web, then for where `menu` is. Had it got there, `menu`
    // would say so again.
    std::thread::sleep(Duration::from_secs(3));
    backend.drain_events(&mut seen).unwrap();
    assert_eq!(asked(&seen, "here").len(), 1, "{seen:?}");
    for page in [hud, menu] {
        let loaded = seen
            .iter()
            .filter(|it| **it == UiEvent::PageLoaded { page });
        assert_eq!(loaded.count(), 1, "{page:?} in {seen:?}");
    }
    assert!(
        !seen.iter().any(|it| matches!(it, UiEvent::Crashed { .. })),
        "{seen:?}"
    );
    // And it is still the same page.
    backend.send_message(hud, br#"{"kind":"again"}"#).unwrap();
    seen.clear();
    let (.., said) = question(&mut backend, &mut seen, "heard");
    assert_eq!(
        said,
        r#"{"from":"https://app.sixm","message":{"kind":"again"}}"#
    );
    backend.shutdown().unwrap();
}

/// The address of this computer in its network, which is not the loopback one.
fn own_address() -> String {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    // Nothing is sent: this only picks the way.
    socket.connect("192.0.2.1:9").unwrap();
    socket.local_addr().unwrap().ip().to_string()
}

/// A page reaches no socket, by any way: its own listeners hear nothing. That they would hear a
/// browser without the helper's switches is not shown here.
fn reaches_no_network(data: &Path) {
    let tcp = TcpListener::bind("0.0.0.0:0").unwrap();
    let udp = UdpSocket::bind("0.0.0.0:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    udp.set_nonblocking(true).unwrap();
    let hosts = format!("['{}', '127.0.0.1', 'localhost']", own_address());
    let port = |it: std::io::Result<std::net::SocketAddr>| it.unwrap().port().to_string();
    let reach = REACH
        .replace("HOSTS", &hosts)
        .replace("TCP", &port(tcp.local_addr()))
        .replace("UDP", &port(udp.local_addr()));

    let launcher = BundleLauncher::new(data.to_owned());
    let clock = Arc::new(VirtualClock::new(0, 0));
    let files = Arc::new(Packages { reach });
    let mut backend = CefBackend::new(Arc::new(launcher), files, || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    next(&mut backend);
    backend
        .create_page(PageId::new(1), &page_of("reach", &["workers"]))
        .unwrap();
    let mut seen = Vec::new();
    let (.., said) = question(&mut backend, &mut seen, "workers");
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    let refused = serde_json::json!({"web": "refused", "other": "refused"});
    assert_eq!(said["dedicated"], refused, "{said}");
    for kind in ["shared", "service"] {
        // It may not start at all.
        assert!(said[kind] == refused || said[kind] == "none", "{said}");
    }
    std::thread::sleep(Duration::from_secs(5));
    let heard = tcp.accept().map(|(_, from)| from);
    assert!(heard.is_err(), "a connection from {heard:?}");
    let heard = udp.recv_from(&mut [0; 2048]);
    assert!(heard.is_err(), "a datagram: {heard:?}");
    backend.shutdown().unwrap();
}

/// What a page stores lasts as long as the helper, which ends when the player leaves a server.
fn keeps_nothing_after_the_helper(data: &Path, program: &Path) {
    let found = |backend: &mut CefBackend, page: u32| {
        let page = PageId::new(page);
        backend
            .create_page(page, &page_of("store", &["kept"]))
            .unwrap();
        let (.., said) = question(backend, &mut Vec::new(), "kept");
        backend.destroy_page(page).unwrap();
        said
    };
    for _ in 0..2 {
        let launcher = BundleLauncher::new(data.to_owned());
        let clock = Arc::new(VirtualClock::new(0, 0));
        let files = Arc::new(Packages::default());
        let mut backend = CefBackend::new(Arc::new(launcher), files, || Some(0), clock);
        backend.start(&UiConfig::default(), None).unwrap();
        next(&mut backend);
        assert_eq!(found(&mut backend, 1), r#"{"kept":null}"#);
        assert_eq!(found(&mut backend, 2), r#"{"kept":"sixm-kept-marker"}"#);
        // Long enough for Chromium to have written it down, if it did.
        std::thread::sleep(Duration::from_secs(8));
        backend.shutdown().unwrap();
        gone(program);
    }
    // Past the capture of `cargo test`, so that the CI log says what Chromium still writes.
    let mut out = io::stderr();
    for file in files_below(&data.join("cache")) {
        let bytes = fs::read(&file).unwrap_or_default();
        writeln!(out, "written: {}, {} bytes", file.display(), bytes.len()).unwrap();
        let marker = b"sixm-kept-marker";
        let found = bytes.windows(marker.len()).any(|it| it == marker);
        assert!(!found, "{} has what a page stored", file.display());
    }
}

/// A session after another has a browser of its own, and never beside the last one.
fn starts_again_once_the_last_has_ended(data: &Path, program: &Path) {
    let launcher = Arc::new(BundleLauncher::new(data.to_owned()));
    let start = || {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let mut backend = CefBackend::new(launcher.clone(), Arc::new(NoFiles), || Some(0), clock);
        backend.start(&UiConfig::default(), None).unwrap();
        let loaded = UiEvent::PageLoaded { page: PageId::HOST };
        assert_eq!(next(&mut backend), [loaded]);
        backend
    };
    start().shutdown().unwrap();
    // Without a look for its processes in between.
    let _second = start();
    let browsers = processes(program)
        .iter()
        .filter(|it| it.kind.is_empty())
        .count();
    assert_eq!(browsers, 1, "the last browser still runs");
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .flat_map(|entry| match entry.path() {
            path if path.is_dir() => files_below(&path),
            path => vec![path],
        })
        .collect()
}

/// How often the focus was renewed in the next `time`.
fn renewals(backend: &mut CefBackend, time: Duration) -> usize {
    let mut events = Vec::new();
    backend.drain_events(&mut events).unwrap();
    events.clear();
    std::thread::sleep(time);
    backend.drain_events(&mut events).unwrap();
    let renewed = |it: &&UiEvent| matches!(it, UiEvent::FocusRenewed { .. });
    events.iter().filter(renewed).count()
}

/// A page is where the client puts it, gets the mouse and the keyboard while it has the focus, and
/// renews that only while it answers.
fn takes_input_of_the_focused_page(data: &Path) {
    let launcher = BundleLauncher::new(data.to_owned());
    let clock = Arc::new(VirtualClock::new(0, 0));
    let files = Arc::new(Packages::default());
    let mut backend = CefBackend::new(Arc::new(launcher), files, || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    next(&mut backend);
    // A page that takes the name another page's frame could have gets nothing meant for that one.
    backend
        .create_page(PageId::new(2), &page_of("thief", &["named"]))
        .unwrap();
    question(&mut backend, &mut Vec::new(), "named");
    let page = PageId::new(1);
    let callbacks = ["clicked", "typed", "resized"];
    backend
        .create_page(page, &page_of("form", &callbacks))
        .unwrap();
    wait_for("the page", || {
        let mut events = Vec::new();
        backend.drain_events(&mut events).unwrap();
        events.contains(&UiEvent::PageLoaded { page }).then_some(())
    });
    let place = CssRect::new(100.0, 50.0, 400.0, 300.0);
    backend.set_visible(page, true, place, 0).unwrap();
    backend.set_focus(Some(page)).unwrap();
    std::thread::sleep(Duration::from_secs(1));

    let at = Point::new(10.0, 20.0);
    for down in [true, false] {
        let button = MouseButton::Left;
        let click = UiInput::Button { button, down, at };
        backend.send_input(page, click).unwrap();
    }
    let mut seen = Vec::new();
    let (.., said) = question(&mut backend, &mut seen, "clicked");
    // Where it was clicked in the page, wherever the page is.
    assert_eq!(said, r#"{"x":10,"y":20}"#);
    let press = |backend: &mut CefBackend, code: u16| {
        for down in [true, false] {
            let key = UiInput::Key { code, down };
            backend.send_input(page, key).unwrap();
        }
    };
    // `a`, then Shift and `b`, then Enter.
    press(&mut backend, 0x41);
    let shift = |backend: &mut CefBackend, down| {
        let key = UiInput::Key { code: 0xA0, down };
        backend.send_input(page, key).unwrap();
    };
    shift(&mut backend, true);
    press(&mut backend, 0x42);
    shift(&mut backend, false);
    press(&mut backend, 0x0D);
    let (.., said) = question(&mut backend, &mut seen, "typed");
    assert_eq!(said, r#"{"value":"aB"}"#);

    backend.resize(CssSize::new(800.0, 600.0), 1.5).unwrap();
    let full = CssRect::new(0.0, 0.0, 800.0, 600.0);
    backend.set_visible(page, true, full, 0).unwrap();
    wait_for("the new size", || {
        backend.drain_events(&mut seen).unwrap();
        let said = asked(&seen, "resized");
        let is_new = said
            .iter()
            .any(|(.., said)| *said == r#"{"w":800,"h":600,"s":1.5}"#);
        is_new.then_some(())
    });

    let answers = renewals(&mut backend, Duration::from_secs(3));
    assert!(answers >= 3, "{answers} renewals in 3 s");
    press(&mut backend, 0x71);
    std::thread::sleep(Duration::from_secs(1));
    let answers = renewals(&mut backend, Duration::from_secs(3));
    assert_eq!(answers, 0, "a page that hangs renews");
    backend.shutdown().unwrap();
}

/// What the browser paints reaches a texture that the game's side can open, or the helper says that
/// it paints on the CPU. Which of the two a runner does, the log says.
fn paints_into_a_shared_texture(data: &Path) {
    let launcher = BundleLauncher::new(data.to_owned());
    let clock = Arc::new(VirtualClock::new(0, 0));
    let files = Arc::new(Packages::default());
    let mut backend = CefBackend::new(Arc::new(launcher), files, || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    next(&mut backend);
    let page = PageId::new(1);
    backend.create_page(page, &page_of("paint", &[])).unwrap();
    wait_for("the page", || {
        let mut events = Vec::new();
        backend.drain_events(&mut events).unwrap();
        events.contains(&UiEvent::PageLoaded { page }).then_some(())
    });
    let full = CssRect::new(0.0, 0.0, 1280.0, 720.0);
    backend.set_visible(page, true, full, 0).unwrap();

    // The same adapter as the helper takes for 0.
    let gpu = d3d::Gpu::new(0);
    let mut out = io::stderr();
    // Looks at each picture until the middle one has this colour. `false`: painted on the CPU.
    let mut until = |backend: &mut CefBackend, what: &str, is_it: fn([u8; 4]) -> bool| {
        wait_for(what, || {
            let mut events = Vec::new();
            backend.drain_events(&mut events).unwrap();
            for event in events {
                match event {
                    UiEvent::Painted { paint, .. } => {
                        let (width, height, pixel) = gpu.look(paint.handle);
                        let number = paint.number;
                        writeln!(out, "paint {number}: {width}x{height}, BGRA {pixel:?}").unwrap();
                        backend.release_texture(paint.texture).unwrap();
                        assert_eq!((width, height), (1280, 720));
                        if is_it(pixel) {
                            return Some(true);
                        }
                    }
                    UiEvent::CpuPaintDropped { .. } => {
                        writeln!(out, "the browser paints on the CPU here").unwrap();
                        return Some(false);
                    }
                    _ => {}
                }
            }
            None
        })
    };
    if until(&mut backend, "a red picture", |[b, _, r, _]| {
        r > 200 && b < 50
    }) {
        backend.send_message(page, b"{}").unwrap();
        until(&mut backend, "a blue picture", |[b, _, r, _]| {
            b > 200 && r < 50
        });
    }
    backend.shutdown().unwrap();
}

/// Asked to run without a sandbox, the helper says why and ends.
fn refuses_without_the_sandbox(program: &Path) {
    let (from_helper, their_out) = io::pipe().unwrap();
    let (their_in, mut to_helper) = io::pipe().unwrap();
    let handles = [
        their_in.as_raw_handle() as HANDLE,
        their_out.as_raw_handle() as HANDLE,
    ];
    for handle in handles {
        // SAFETY: a handle that is open.
        let marked =
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        assert!(marked != 0, "{}", io::Error::last_os_error());
    }
    let mut helper = Command::new(program)
        .arg("--no-sandbox")
        .arg(format!("--sixm-in={}", handles[0]))
        .arg(format!("--sixm-out={}", handles[1]))
        .spawn()
        .unwrap();
    drop((their_in, their_out));
    let start = ToHelper::Start {
        protocol: PROTOCOL,
        log_severity: 99,
        max_fps: 60,
        adapter: 0,
    };
    wire::write(&mut to_helper, &start, b"").unwrap();
    let (said, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut from_helper = from_helper;
        while let Ok((message, _)) = wire::read::<FromHelper>(&mut from_helper) {
            let _ = said.send(message);
        }
    });
    let hello = heard.recv_timeout(PATIENCE).unwrap();
    assert_eq!(hello, FromHelper::Hello { protocol: PROTOCOL });
    let refusal = heard.recv_timeout(PATIENCE).unwrap();
    assert!(
        matches!(&refusal, FromHelper::Failed { page: 0, detail } if detail.contains("sandbox")),
        "{refusal:?}"
    );
    assert_eq!(helper.wait().unwrap().code(), Some(3));
}

#[test]
fn the_helper_runs_in_the_sandbox_or_not_at_all() {
    let zip = std::env::var_os("SIXM_CEF_BUNDLE").filter(|it| !it.is_empty());
    let Some(zip) = zip.map(PathBuf::from) else {
        // `cargo test` hides what a passed test prints: on CI a missing bundle must not pass.
        assert!(
            std::env::var_os("CI").is_none(),
            "CI has to set SIXM_CEF_BUNDLE"
        );
        eprintln!("skipped: SIXM_CEF_BUNDLE is not set");
        return;
    };
    // Below the user's own folder: a bundle is not installed where others can write.
    let data = Folder(std::env::temp_dir().join(format!("sixm-cef-{}", std::process::id())));
    // The helper logs as much as the client does.
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::INFO)
        .with_test_writer()
        .init();
    install(&zip, &data.0);
    let found = check_install(&data.0).unwrap();
    let (data, program) = (&data.0, &found.helper_path);
    let parts: [(&str, &dyn Fn()); 8] = [
        ("sandbox", &|| runs_in_the_sandbox(data, program)),
        ("pages", &|| serves_the_pages_of_resources(data)),
        ("network", &|| reaches_no_network(data)),
        ("storage", &|| keeps_nothing_after_the_helper(data, program)),
        ("input", &|| takes_input_of_the_focused_page(data)),
        ("paint", &|| paints_into_a_shared_texture(data)),
        ("again", &|| {
            starts_again_once_the_last_has_ended(data, program)
        }),
        ("no sandbox", &|| refuses_without_the_sandbox(program)),
    ];
    // Past the capture of `cargo test`: a passed run says on what it ran, too.
    let mut out = io::stderr();
    for adapter in d3d::adapters() {
        writeln!(out, "adapter: {adapter}").unwrap();
    }
    let log = data.join("logs").join("cef.log");
    // Each part runs whatever became of the others: a run on CI should say all it can.
    let mut failed = Vec::new();
    for (name, part) in parts {
        println!("=== {name}");
        let _ = fs::remove_file(&log);
        let ran = catch_unwind(AssertUnwindSafe(|| {
            let _logs = Logs(data.clone());
            part();
        }));
        let ended = catch_unwind(|| gone(program));
        let said = fs::read_to_string(&log).unwrap_or_default();
        let count = |what: &str| said.lines().filter(|it| it.contains(what)).count();
        let ends = count("GPU process exited unexpectedly");
        let images = count("Could not find SharedImageBackingFactory");
        writeln!(
            out,
            "{name}: GPU process ends {ends}, images not made {images}"
        )
        .unwrap();
        if ran.and(ended).is_err() {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}
