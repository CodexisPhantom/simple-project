//! The check of the sandbox on Windows itself. It has to say yes there: a wrong no takes the pages
//! from every player (ui.md §8).
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::ptr::{null, null_mut};

use sixm_ui_cef::sandbox;
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, CreateWellKnownSid, GetSidSubAuthority, GetSidSubAuthorityCount,
    GetTokenInformation, LUA_TOKEN, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ALL_ACCESS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, WinMediumLabelSid,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
    PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};

/// The integrity level of the programs of a user.
const MEDIUM: u32 = 0x2000;

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a new handle that nothing else closes.
    unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) }
}

fn own_token(access: u32) -> OwnedHandle {
    let mut token = 0;
    // SAFETY: the handle of this process, and a place for the new one.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) };
    assert!(opened != 0, "{}", std::io::Error::last_os_error());
    owned(token)
}

fn integrity() -> u32 {
    let token = own_token(TOKEN_QUERY);
    let mut label = [0u64; 32];
    let mut length = 0;
    // SAFETY: the buffer is as long as it says, and aligned for a pointer.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle() as HANDLE,
            TokenIntegrityLevel,
            label.as_mut_ptr().cast(),
            size_of_val(&label) as u32,
            &mut length,
        )
    };
    assert!(read != 0, "{}", std::io::Error::last_os_error());
    // SAFETY: the call filled the buffer with this structure, whose SID has at least one part.
    unsafe {
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
        *GetSidSubAuthority(sid, last)
    }
}

#[test]
fn windows_enforces_it() {
    assert!(sandbox::check(&std::env::temp_dir()));
}

#[test]
#[ignore = "started by also_from_a_process_of_medium_integrity"]
fn at_medium_integrity() {
    assert_eq!(integrity(), MEDIUM);
    assert!(sandbox::check(&std::env::temp_dir()));
}

/// A client that was not started as an administrator starts a helper of medium integrity. The test
/// runner is one, so this program is started again as a normal user's.
#[test]
fn also_from_a_process_of_medium_integrity() {
    let token = own_token(TOKEN_ALL_ACCESS);
    let mut user = 0;
    // SAFETY: an open token and a place for the new one.
    let made = unsafe {
        CreateRestrictedToken(
            token.as_raw_handle() as HANDLE,
            LUA_TOKEN,
            0,
            null(),
            0,
            null(),
            0,
            null(),
            &mut user,
        )
    };
    assert!(made != 0, "{}", std::io::Error::last_os_error());
    let user = owned(user);
    let mut sid = [0u32; 17];
    let mut size = size_of_val(&sid) as u32;
    // SAFETY: the buffer is as long as `size` says.
    let found = unsafe {
        CreateWellKnownSid(
            WinMediumLabelSid,
            null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        )
    };
    assert!(found != 0, "{}", std::io::Error::last_os_error());
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: sid.as_mut_ptr().cast(),
            Attributes: SE_GROUP_INTEGRITY as u32,
        },
    };
    // SAFETY: the label and its SID live until the call returns.
    let lowered = unsafe {
        SetTokenInformation(
            user.as_raw_handle() as HANDLE,
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>() as u32 + size,
        )
    };
    assert!(lowered != 0, "{}", std::io::Error::last_os_error());

    let program = std::env::current_exe().unwrap();
    let mut command: Vec<u16> = "\"".encode_utf16().collect();
    command.extend(program.as_os_str().encode_wide());
    command.extend("\" --ignored --exact at_medium_integrity\0".encode_utf16());
    // SAFETY: zero is a valid value of both.
    let (mut start, mut child): (STARTUPINFOW, PROCESS_INFORMATION) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    start.cb = size_of::<STARTUPINFOW>() as u32;
    // SAFETY: a command line that ends with a zero and may be written to, and structures that live
    // until the call returns.
    let started = unsafe {
        CreateProcessAsUserW(
            user.as_raw_handle() as HANDLE,
            null(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &start,
            &mut child,
        )
    };
    assert!(started != 0, "{}", std::io::Error::last_os_error());
    let (process, _thread) = (owned(child.hProcess), owned(child.hThread));
    let handle = process.as_raw_handle() as HANDLE;
    // SAFETY: a process of this test.
    let waited = unsafe { WaitForSingleObject(handle, 60_000) };
    assert_eq!(waited, WAIT_OBJECT_0);
    let mut code = u32::MAX;
    // SAFETY: the same process, and a place for its code.
    assert!(unsafe { GetExitCodeProcess(handle, &mut code) } != 0);
    assert_eq!(
        code, 0,
        "the check says no at medium integrity, or the test there fails"
    );
}
