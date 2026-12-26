//! What of the test is Windows' own: what is seen of a process, and the pipes of a helper.

use std::io::{self, Read, Write as _};
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;

use sixm_telemetry::VirtualClock;
use sixm_ui::{CssRect, PageId, UiBackend as _, UiConfig, UiEvent};
use sixm_ui_cef::CefBackend;
use sixm_ui_cef::launch::BundleLauncher;

use sixm_ui_cef::wire::{self, ToHelper};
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

use crate::{Packages, Part, next, page_of, wait_for};

#[path = "../../../../crates/adapters/ui-cef/tests/d3d/mod.rs"]
mod d3d;

/// The integrity levels of Windows: nothing, low, and that of the programs of a user.
const UNTRUSTED: u32 = 0;
const LOW: u32 = 0x1000;
const MEDIUM: u32 = 0x2000;

/// The processes of CEF that show the sandbox.
pub(crate) const KINDS: &[&str] = &["renderer", "gpu-process"];

/// One process of the helper's program.
pub(crate) struct Seen {
    pub(crate) id: u32,
    /// `--type` of its command line, empty for the browser process.
    pub(crate) kind: String,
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

/// `None` for a process that is just ending.
fn command_line(process: &OwnedHandle) -> Option<String> {
    const STATUS_PROCESS_IS_TERMINATING: i32 = 0xc000_010a_u32 as i32;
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
    if status == STATUS_PROCESS_IS_TERMINATING {
        return None;
    }
    assert!(status >= 0, "the command line cannot be read: {status:#x}");
    let length = (buffer[0] & 0xffff) as usize / 2;
    let start = buffer[1] as usize as *const u16;
    // SAFETY: the string points into the buffer and has this length.
    let text = unsafe { std::slice::from_raw_parts(start, length) };
    Some(String::from_utf16_lossy(text))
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
pub(crate) fn processes(program: &Path) -> Vec<Seen> {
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
            && let Some(command) = command_line(&process)
        {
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

/// The processes of CEF are what ui.md says.
pub(crate) fn check_sandbox(seen: &[Seen]) {
    for process in seen {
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

    // Past the capture of `cargo test`: a passed run says on what it ran, too.
    let mut out = io::stderr();
    for adapter in d3d::adapters() {
        writeln!(out, "adapter: {adapter}").unwrap();
    }
    // The same adapter as the helper takes for 0.
    let gpu = d3d::Gpu::new(0);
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

/// The parts that only Windows has.
pub(crate) fn more_parts<'a>(data: &'a Path, _: &'a Path) -> Vec<Part<'a>> {
    vec![(
        "paint",
        Box::new(move || paints_into_a_shared_texture(data)),
    )]
}

/// Lets a child of this process have the handle, as far as it is up to the handle.
pub(crate) fn inheritable(handle: &impl std::os::windows::io::AsRawHandle) {
    // SAFETY: a handle that is open.
    let marked = unsafe {
        SetHandleInformation(
            handle.as_raw_handle() as HANDLE,
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    assert!(marked != 0, "{}", io::Error::last_os_error());
}

pub(crate) fn kill(id: u32) {
    let handle = open(PROCESS_TERMINATE, id).unwrap();
    // SAFETY: a process of this test.
    assert!(unsafe { TerminateProcess(handle.as_raw_handle() as HANDLE, 1) } != 0);
}

/// Starts the helper by hand with `argument` and says `start` to it: what it says, what it hears, and
/// the process.
pub(crate) fn helper_by_hand(
    program: &Path,
    argument: &str,
    start: &ToHelper,
) -> (Box<dyn Read + Send>, Box<dyn Send>, Child) {
    let (from_helper, their_out) = io::pipe().unwrap();
    let (their_in, mut to_helper) = io::pipe().unwrap();
    inheritable(&their_in);
    inheritable(&their_out);
    let helper = Command::new(program)
        .arg(argument)
        .arg(format!("--sixm-in={}", their_in.as_raw_handle() as HANDLE))
        .arg(format!(
            "--sixm-out={}",
            their_out.as_raw_handle() as HANDLE
        ))
        .spawn()
        .unwrap();
    drop((their_in, their_out));
    wire::write(&mut to_helper, start, b"").unwrap();
    to_helper.flush().unwrap();
    (Box::new(from_helper), Box::new(to_helper), helper)
}
