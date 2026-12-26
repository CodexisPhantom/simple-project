//! Whether what Chromium's sandbox stands on works here: on Windows a restricted token, on Linux user
//! namespaces and seccomp (ui.md §8). Without it there are no pages. There is no switch that skips the
//! check.
//!
//! Only the effect counts, not what a call answers: Wine answers every one with success and restricts
//! nothing, and Ubuntu makes a user namespace in which nothing is allowed.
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

#[cfg(target_os = "linux")]
pub use namespaces::check;

#[cfg(target_os = "linux")]
mod namespaces {
    use std::ffi::CStr;
    use std::io;

    use crate::wire::{NO_SANDBOX, NO_USER_NAMESPACES};

    /// Tries, in a child that ends at once, what Chromium's sandbox does: a user namespace of its own,
    /// in it namespaces of processes and of the network, and a filter of system calls. The error is
    /// what the helper tells the client.
    pub fn check() -> Result<(), &'static str> {
        // SAFETY: they only answer numbers.
        let (user, group) = unsafe { (libc::getuid(), libc::getgid()) };
        // Made before the fork: the child may not allocate.
        let users = format!("{user} {user} 1");
        let groups = format!("{group} {group} 1");
        // SAFETY: the child calls only what is sound between fork and exit, and ends without
        // returning.
        let child = unsafe { libc::fork() };
        if child == 0 {
            // SAFETY: in the child of a fork.
            let failed = unsafe { attempt(users.as_bytes(), groups.as_bytes()) };
            // SAFETY: ends the child without what an orderly exit would run.
            unsafe { libc::_exit(failed) };
        }
        if child < 0 {
            return Err(NO_USER_NAMESPACES);
        }
        let mut status = 0;
        // SAFETY: our own child, and a place for what became of it.
        while unsafe { libc::waitpid(child, &mut status, 0) } < 0 {
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(NO_USER_NAMESPACES);
            }
        }
        match libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status)) {
            Some(0) => Ok(()),
            Some(2) => Err(NO_SANDBOX),
            _ => Err(NO_USER_NAMESPACES),
        }
    }

    /// 0: all of it works. 1: the namespaces do not. 2: the filter does not.
    ///
    /// # Safety
    /// Only in the child of a fork, which ends right after.
    unsafe fn attempt(users: &[u8], groups: &[u8]) -> i32 {
        // SAFETY: flags and no memory. A child of a fork has one thread, as this needs.
        if unsafe { libc::unshare(libc::CLONE_NEWUSER) } != 0
            || !put(c"/proc/self/setgroups", b"deny")
            || !put(c"/proc/self/uid_map", users)
            || !put(c"/proc/self/gid_map", groups)
            // SAFETY: as above. This needs the rights that the new namespace gives.
            || unsafe { libc::unshare(libc::CLONE_NEWPID | libc::CLONE_NEWNET) } != 0
        {
            return 1;
        }
        let step = |code: u32, value: u32, yes: u8, no: u8| libc::sock_filter {
            code: code as u16,
            jt: yes,
            jf: no,
            k: value,
        };
        // `getppid` is refused, everything else allowed: whether the filter is obeyed shows.
        let mut filter = [
            step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
            step(
                libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
                libc::SYS_getppid as u32,
                0,
                1,
            ),
            step(
                libc::BPF_RET | libc::BPF_K,
                libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
                0,
                0,
            ),
            step(libc::BPF_RET | libc::BPF_K, libc::SECCOMP_RET_ALLOW, 0, 0),
        ];
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        // SAFETY: numbers, and a program that lives until the call returns. Chromium puts its filter
        // on all threads at once, so that is what is tried.
        let is_set = unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
                && libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    libc::SECCOMP_FILTER_FLAG_TSYNC,
                    &program,
                ) == 0
        };
        // SAFETY: a call that takes nothing.
        let is_obeyed = is_set
            && unsafe { libc::syscall(libc::SYS_getppid) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if is_obeyed { 0 } else { 2 }
    }

    /// Writes `text` to the file at `path` in one call.
    fn put(path: &CStr, text: &[u8]) -> bool {
        // SAFETY: the path ends in a zero, the text has its length, and the file is closed once.
        unsafe {
            let file = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if file < 0 {
                return false;
            }
            let written = libc::write(file, text.as_ptr().cast(), text.len());
            libc::close(file);
            usize::try_from(written) == Ok(text.len())
        }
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
