//! Whether a restricted token restricts anything here (ui.md §8). Chromium's sandbox stands on that,
//! and without it there are no pages. There is no switch that skips the check.
//!
//! Only the effect counts, not what a call answers: Wine answers every one with success and restricts
//! nothing.
//!
//! shortcut: integrity levels and job limits are not tried. Try them when a system passes this and
//! enforces neither.

#[cfg(any(windows, test))]
/// `ERROR_ACCESS_DENIED` of Windows.
const ACCESS_DENIED: u32 = 5;

#[cfg(any(windows, test))]
/// Decides from two attempts to open a file that the user can open: `control` as the process is, and
/// `restricted` with a token that must not open anything. Each is the error of Windows, 0 when the
/// file opened, and `None` when it could not be tried.
fn is_enforced(control: Option<u32>, restricted: Option<u32>) -> bool {
    control == Some(0) && restricted == Some(ACCESS_DENIED)
}

#[cfg(windows)]
pub use probe::check;

#[cfg(windows)]
mod probe {
    use std::fs::File;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, ImpersonateLoggedOnUser,
        RevertToSelf, SID_AND_ATTRIBUTES, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY,
        WinNullSid,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// Makes a file in `folder` and tries to open it on a thread of its own, under a token whose only
    /// restricting SID is the Null SID, as in Chromium's sandbox. Whether that was refused.
    pub fn check(folder: &Path) -> bool {
        let file = folder.join(format!("sandbox-check-{}", std::process::id()));
        if std::fs::write(&file, b"").is_err() {
            return false;
        }
        let control = Some(open(&file));
        let tried = file.clone();
        // A panic is an answer too: the thread is gone, and its token with it.
        let restricted = std::thread::spawn(move || {
            wear_nobody()?;
            let error = open(&tried);
            // SAFETY: ends what `wear_nobody` began on this thread, which ends here anyway.
            unsafe { RevertToSelf() };
            Some(error)
        });
        let restricted = restricted.join().ok().flatten();
        let _ = std::fs::remove_file(&file);
        super::is_enforced(control, restricted)
    }

    fn open(file: &Path) -> u32 {
        let error = File::open(file).err();
        error.map_or(0, |it| {
            let code = it.raw_os_error().and_then(|code| u32::try_from(code).ok());
            code.unwrap_or(u32::MAX)
        })
    }

    /// Puts the calling thread under a copy of the process's token that no access list grants
    /// anything. `None` when that cannot be done.
    fn wear_nobody() -> Option<()> {
        let mut own = 0;
        let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_IMPERSONATE;
        // SAFETY: the handle of this process, and a place for the new one.
        if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) } == 0 {
            return None;
        }
        let own = owned(own);
        // The longest SID there is, aligned.
        let mut sid = [0u32; 17];
        let mut size = size_of_val(&sid) as u32;
        let buffer = sid.as_mut_ptr().cast();
        // SAFETY: the buffer is as long as `size` says.
        if unsafe { CreateWellKnownSid(WinNullSid, null_mut(), buffer, &mut size) } == 0 {
            return None;
        }
        let nobody = SID_AND_ATTRIBUTES {
            Sid: buffer,
            Attributes: 0,
        };
        let mut restricted = 0;
        // SAFETY: an open token, one SID that lives until the call returns, and a place for the new
        // token.
        let made = unsafe {
            CreateRestrictedToken(
                own.as_raw_handle() as HANDLE,
                DISABLE_MAX_PRIVILEGE,
                0,
                null(),
                0,
                null(),
                1,
                &nobody,
                &mut restricted,
            )
        };
        if made == 0 {
            return None;
        }
        let restricted = owned(restricted);
        // SAFETY: an open token, a restricted copy of our own, which a thread may wear.
        let worn = unsafe { ImpersonateLoggedOnUser(restricted.as_raw_handle() as HANDLE) };
        (worn != 0).then_some(())
    }

    fn owned(handle: HANDLE) -> OwnedHandle {
        // SAFETY: a new handle that nothing else closes.
        unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) }
    }
}

#[cfg(test)]
mod tests {
    use super::{ACCESS_DENIED, is_enforced};

    #[test]
    fn only_a_file_that_opens_and_then_does_not_is_a_sandbox() {
        assert!(is_enforced(Some(0), Some(ACCESS_DENIED)));
        // Wine: the token is worn, and the file opens.
        assert!(!is_enforced(Some(0), Some(0)));
        // Refused for some other reason: that says nothing of the token.
        assert!(!is_enforced(Some(0), Some(2)));
        assert!(!is_enforced(Some(0), Some(1346)));
        // No token, or a panic.
        assert!(!is_enforced(Some(0), None));
        // A file that does not open without the token proves nothing.
        assert!(!is_enforced(Some(ACCESS_DENIED), Some(ACCESS_DENIED)));
        assert!(!is_enforced(None, Some(ACCESS_DENIED)));
    }
}
