//! Small Win32 helpers shared by the spike modules.

use std::path::Path;

use windows_sys::Win32::Foundation::{GetLastError, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;

/// UTF-16 with a trailing NUL for a `PCWSTR` argument.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 with a trailing NUL for a filesystem path.
pub(crate) fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// The current thread's Win32 error code.
pub(crate) fn last_error_code() -> u32 {
    // SAFETY: GetLastError has no preconditions and only reads thread-local state.
    unsafe { GetLastError() }
}

/// Whether `handle` is a real handle (not null and not `INVALID_HANDLE_VALUE`).
pub(crate) fn is_valid_handle(handle: HANDLE) -> bool {
    handle != 0 && handle != INVALID_HANDLE_VALUE
}

/// Full path of a loaded module, or the current executable when `module` is null.
pub(crate) fn module_path(module: HMODULE) -> String {
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: `buffer` is valid for writes of `buffer.len()` u16 values; `GetModuleFileNameW`
    // writes at most that many and null-terminates or returns the truncated length.
    let len = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) };
    let len = usize::try_from(len)
        .unwrap_or(0)
        .min(buffer.len().saturating_sub(1));
    String::from_utf16_lossy(&buffer[..len])
}
