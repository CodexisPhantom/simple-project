//! The Windows calls that the standard library has no function for.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    ERROR_USER_MAPPED_FILE, GENERIC_ALL, GENERIC_WRITE, LocalFree, PSID,
};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation,
    IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
    TokenUser, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid, WinCreatorOwnerSid,
    WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_DATA, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Everything that lets somebody change what is in a folder, or who may.
const WRITE: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Moves `staged` to `target` in one step. What was there is at `backup` afterwards.
pub(crate) fn replace(staged: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    let has_target = target.exists();
    let [staged, target, backup] = [staged, target, backup].map(wide);
    let done = if has_target {
        // SAFETY: the three names end with a zero and live until the call returns, and the two
        // reserved arguments are null as documented.
        unsafe {
            ReplaceFileW(
                target.as_ptr(),
                staged.as_ptr(),
                backup.as_ptr(),
                0,
                null(),
                null(),
            )
        }
    } else {
        let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
        // SAFETY: both names end with a zero and live until the call returns.
        unsafe { MoveFileExW(staged.as_ptr(), target.as_ptr(), flags) }
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether trying again later may help: a game or a virus scanner has the file open.
pub(crate) fn is_locked(error: &io::Error) -> bool {
    const LOCKED: [u32; 3] = [
        ERROR_SHARING_VIOLATION,
        ERROR_ACCESS_DENIED,
        ERROR_USER_MAPPED_FILE,
    ];
    let code = error.raw_os_error();
    code.is_some_and(|code| LOCKED.contains(&code.cast_unsigned()))
}

/// Whether anybody but this user, the administrators and the system can change what is in `folder`.
pub(crate) fn others_can_write(folder: &Path) -> io::Result<bool> {
    let user = CurrentUser::get()?;
    let security = Security::of(folder)?;
    // Its owner can give himself any right, and without a list everybody has all of them.
    if !user.trusts(security.owner) || security.list.is_null() {
        return Ok(true);
    }
    // SAFETY: the list is not null and belongs to the descriptor that `security` keeps.
    let count = u32::from(unsafe { (*security.list).AceCount });
    for index in 0..count {
        let mut entry: *mut c_void = null_mut();
        // SAFETY: the list is valid as above, and `entry` is a place for a pointer.
        if unsafe { GetAce(security.list, index, &raw mut entry) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: every entry starts with a header, and `GetAce` returned one that is in the list.
        let kind = u32::from(unsafe { (*entry).Header.AceType });
        if kind != ACCESS_ALLOWED_ACE_TYPE && kind != ACCESS_ALLOWED_CALLBACK_ACE_TYPE {
            continue;
        }
        // SAFETY: an entry of both kinds has the rights after the header, and then the account.
        let (rights, account) = unsafe { ((*entry).Mask, (&raw mut (*entry).SidStart).cast()) };
        // An entry that is only for new files counts too: the DLL will be one.
        if rights & WRITE != 0 && !user.trusts(account) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The owner of a file and who may do what with it.
struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
    /// Both point into the descriptor.
    owner: PSID,
    list: *mut ACL,
}

impl Security {
    fn of(path: &Path) -> io::Result<Self> {
        let path = wide(path);
        let mut security = Self {
            descriptor: null_mut(),
            owner: null_mut(),
            list: null_mut(),
        };
        // SAFETY: the name ends with a zero, and every other pointer is null or a place for the
        // pointer that the call writes.
        let error = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &raw mut security.owner,
                null_mut(),
                &raw mut security.list,
                null_mut(),
                &raw mut security.descriptor,
            )
        };
        if error != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(error.cast_signed()));
        }
        Ok(security)
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: the descriptor is null or came from `GetNamedSecurityInfoW`, which says to free it
        // so, and nothing points into it any more.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// The account that this process runs as.
struct CurrentUser {
    /// A `TOKEN_USER` and the account it points to. Of `u64` for the alignment.
    token: Vec<u64>,
}

impl CurrentUser {
    fn get() -> io::Result<Self> {
        let mut handle = 0;
        // SAFETY: the pseudo handle of this process is always valid, `handle` is a place for one.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // The longest account has 68 bytes.
        let mut token = vec![0_u64; 32];
        let size = (token.len() * size_of::<u64>()) as u32;
        let mut used = 0;
        // SAFETY: the buffer has `size` bytes and is aligned for a `TOKEN_USER`.
        let done = unsafe {
            GetTokenInformation(
                handle,
                TokenUser,
                token.as_mut_ptr().cast(),
                size,
                &raw mut used,
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: the handle was opened above and is not used again.
        unsafe { CloseHandle(handle) };
        if done == 0 {
            return Err(error);
        }
        Ok(Self { token })
    }

    /// Whether `account` is this user, or one that can change every file anyway.
    fn trusts(&self, account: PSID) -> bool {
        // The last two stand for whoever owns a file.
        const TRUSTED: [i32; 4] = [
            WinLocalSystemSid,
            WinBuiltinAdministratorsSid,
            WinCreatorOwnerSid,
            WinCreatorOwnerRightsSid,
        ];
        // SAFETY: `get` filled the buffer with a `TOKEN_USER`, and the buffer has not moved since.
        let user = unsafe { (*self.token.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        // SAFETY: both accounts are valid: one is in the buffer, the caller has the other from a
        // descriptor.
        unsafe {
            EqualSid(user, account) != 0
                || TRUSTED.iter().any(|it| IsWellKnownSid(account, *it) != 0)
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(once(0)).collect()
}
