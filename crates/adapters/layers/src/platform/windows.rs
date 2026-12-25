//! The Windows calls that the standard library has no function for.
#![allow(unsafe_code)]

use std::ffi::{OsString, c_void};
use std::io;
use std::iter::once;
use std::mem::zeroed;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::slice::from_raw_parts;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_NOT_FOUND,
    ERROR_SHARING_VIOLATION, ERROR_SUCCESS, ERROR_USER_MAPPED_FILE, GENERIC_ALL, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE, LocalFree, PSID, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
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
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use zeroize::Zeroizing;

/// What the store has under `name`: a user and a secret.
pub(crate) fn read_credential(name: &str) -> io::Result<Option<(String, Zeroizing<String>)>> {
    let name = wide(Path::new(name));
    let mut found: *mut CREDENTIALW = null_mut();
    // SAFETY: the name ends with a zero and lives until the call returns, and `found` is a place for
    // the pointer that it writes.
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &raw mut found) } == 0 {
        return match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(ERROR_NOT_FOUND.cast_signed()) => Ok(None),
            error => Err(error),
        };
    }
    // SAFETY: the call succeeded, so `found` points to a credential until it is freed below. Its user
    // is null or ends with a zero, and its secret has the size that it says.
    let (user, secret) = unsafe {
        let credential = &*found;
        let mut length = 0;
        while !credential.UserName.is_null() && *credential.UserName.add(length) != 0 {
            length += 1;
        }
        let user = match length {
            0 => String::new(),
            _ => String::from_utf16_lossy(from_raw_parts(credential.UserName, length)),
        };
        let secret = match credential.CredentialBlobSize {
            0 => &[],
            size => from_raw_parts(credential.CredentialBlob, size as usize),
        };
        (user, String::from_utf8(secret.to_vec()))
    };
    // SAFETY: it came from `CredReadW`, and nothing points into it any more.
    unsafe { CredFree(found.cast()) };
    match secret {
        Ok(secret) => Ok(Some((user, secret.into()))),
        // Not what `write_credential` writes.
        Err(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Puts a user and a secret into the store, for this user on this computer.
pub(crate) fn write_credential(name: &str, user: &str, secret: &str) -> io::Result<()> {
    let [mut name, mut user] = [name, user].map(|it| wide(Path::new(it)));
    let mut secret = Zeroizing::new(secret.as_bytes().to_vec());
    // SAFETY: the structure is made of numbers and pointers, for which zero is a value.
    let mut credential: CREDENTIALW = unsafe { zeroed() };
    credential.Type = CRED_TYPE_GENERIC;
    credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
    credential.TargetName = name.as_mut_ptr();
    credential.UserName = user.as_mut_ptr();
    credential.CredentialBlobSize = secret.len() as u32;
    credential.CredentialBlob = secret.as_mut_ptr();
    // SAFETY: both names end with a zero, the size is that of the secret, and all three live until
    // the call returns.
    if unsafe { CredWriteW(&raw const credential, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Takes them out of it.
pub(crate) fn delete_credential(name: &str) -> io::Result<()> {
    let name = wide(Path::new(name));
    // SAFETY: the name ends with a zero and lives until the call returns.
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        error if error.raw_os_error() == Some(ERROR_NOT_FOUND.cast_signed()) => Ok(()),
        error => Err(error),
    }
}

/// Everything that lets somebody change what is in a folder, or who may.
const WRITE: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Where Windows looks for the program that opens links. This place is of the user alone.
fn links_key(scheme: &str) -> String {
    format!(r"Software\Classes\{scheme}")
}

/// Windows puts the link where `%1` is. In quotes, so that it stays one argument.
fn links_command_of(program: &Path) -> String {
    format!("\"{}\" \"%1\"", program.display())
}

/// Makes `program` open the `scheme` links of this user.
pub(crate) fn register_links(scheme: &str, program: &Path) -> io::Result<()> {
    let command = &links_command_of(program);
    if links_command(scheme)?.as_deref() == Some(command) {
        return Ok(());
    }
    let key = links_key(scheme);
    set_text(&key, "", "URL:SixM")?;
    // Its presence says that the key is a kind of link.
    set_text(&key, "URL Protocol", "")?;
    set_text(&format!(r"{key}\shell\open\command"), "", command)
}

/// Removes the key if it still leads to `program`.
pub(crate) fn unregister_links(scheme: &str, program: &Path) -> io::Result<()> {
    if links_command(scheme)?.as_deref() != Some(&links_command_of(program)) {
        return Ok(());
    }
    let key = wide(Path::new(&links_key(scheme)));
    // SAFETY: the name ends with a zero and lives until the call returns.
    registry(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) })
}

/// What opens the links now. `None` when nothing does.
fn links_command(scheme: &str) -> io::Result<Option<String>> {
    let key = format!(r"{}\shell\open\command", links_key(scheme));
    let (key, name) = (wide(Path::new(&key)), wide(Path::new("")));
    // The longest command line that Windows accepts, with its zero.
    let mut text = vec![0_u16; 32_768];
    let mut bytes = size_of_val(&text[..]) as u32;
    // SAFETY: both names end with a zero. `bytes` is the size of `text`, and Windows writes no more
    // than that into it and a zero at the end; both live until the call returns.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    registry(code)?;
    text.truncate((bytes as usize / 2).saturating_sub(1));
    Ok(Some(String::from_utf16_lossy(&text)))
}

/// Sets a text in the part of the registry that belongs to the user, and makes the keys above it.
fn set_text(key: &str, name: &str, text: &str) -> io::Result<()> {
    let [key, name, text] = [key, name, text].map(|it| wide(Path::new(it)));
    // SAFETY: the names end with a zero, the size is that of `text` with its zero, and all three live
    // until the call returns.
    registry(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            size_of_val(&text[..]) as u32,
        )
    })
}

fn registry(code: u32) -> io::Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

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

/// The id of a process whose executable is called `exe_name` and is below `root`, or does not tell.
pub(crate) fn running(exe_name: &str, root: &Path) -> io::Result<Option<u32>> {
    let root = comparable(root);
    // SAFETY: the call takes two numbers and returns a handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = Handle(snapshot);
    // SAFETY: the structure is made of numbers, for which zero is a value.
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the handle is open, and the entry has the size that it says.
    let mut has_entry = unsafe { Process32FirstW(snapshot.0, &raw mut entry) } != 0;
    while has_entry {
        let name = entry.szExeFile.split(|unit| *unit == 0).next();
        let name = String::from_utf16_lossy(name.unwrap_or_default());
        let pid = entry.th32ProcessID;
        if name.eq_ignore_ascii_case(exe_name)
            && image_of(pid).is_none_or(|image| comparable(&image).starts_with(&root))
        {
            return Ok(Some(pid));
        }
        // SAFETY: as above.
        has_entry = unsafe { Process32NextW(snapshot.0, &raw mut entry) } != 0;
    }
    match io::Error::last_os_error() {
        error if error.raw_os_error() == Some(ERROR_NO_MORE_FILES.cast_signed()) => Ok(None),
        error => Err(error),
    }
}

/// Waits until a process of this user has ended, and returns whether it has.
pub(crate) fn wait_for_end(pid: u32, patience: Duration) -> io::Result<bool> {
    // SAFETY: the call takes numbers and returns a handle, zero when it fails.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process == 0 {
        // It is gone, or somebody else has the number by now.
        return Ok(true);
    }
    let process = Handle(process);
    let patience = u32::try_from(patience.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: the handle is open.
    match unsafe { WaitForSingleObject(process.0, patience) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The executable of a process, if this user may know.
fn image_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: the call takes numbers and returns a handle, zero when it fails.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process == 0 {
        return None;
    }
    let process = Handle(process);
    // The longest path there is.
    let mut path = vec![0; 32 * 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is open, and the buffer has the length that it says.
    let done =
        unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &raw mut length) };
    let path = path.get(..length as usize).filter(|_| done != 0)?;
    Some(OsString::from_wide(path).into())
}

/// A path that can be compared with another one: without links, and in lower case.
fn comparable(path: &Path) -> PathBuf {
    let whole = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    whole.to_string_lossy().to_lowercase().into()
}

/// An open handle.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: whoever makes one gives it a handle that is open and used nowhere else.
        unsafe { CloseHandle(self.0) };
    }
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
        let handle = Handle(handle);
        // The longest account has 68 bytes.
        let mut token = vec![0_u64; 32];
        let size = (token.len() * size_of::<u64>()) as u32;
        let mut used = 0;
        // SAFETY: the buffer has `size` bytes and is aligned for a `TOKEN_USER`.
        let done = unsafe {
            GetTokenInformation(
                handle.0,
                TokenUser,
                token.as_mut_ptr().cast(),
                size,
                &raw mut used,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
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

#[cfg(test)]
mod tests {
    use super::*;

    /// With a scheme of its own: this is the real registry of whoever runs the test.
    #[test]
    fn links_belong_to_the_program_that_registered_last() {
        let scheme = format!("sixm-test-{}", std::process::id());
        let (one, two) = (Path::new(r"C:\a b\one.exe"), Path::new("two.exe"));
        let is = |expected: Option<&Path>| {
            let found = links_command(&scheme).expect("readable");
            assert_eq!(found, expected.map(links_command_of));
        };
        is(None);
        for program in [one, one, two] {
            register_links(&scheme, program).expect("registered");
            is(Some(program));
        }
        unregister_links(&scheme, one).expect("nothing to do");
        is(Some(two));
        unregister_links(&scheme, two).expect("removed");
        is(None);
        unregister_links(&scheme, two).expect("nothing to do");
    }

    #[test]
    fn the_link_is_one_argument_of_the_program() {
        let program = Path::new(r"C:\Program Files\SixM\sixm-launcher.exe");
        let expected = r#""C:\Program Files\SixM\sixm-launcher.exe" "%1""#;
        assert_eq!(links_command_of(program), expected);
    }
}
