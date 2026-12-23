//! Small Win32 helpers shared by the spike modules.

use std::path::Path;

use windows_sys::Win32::Foundation::{BOOL, GetLastError, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::ProcessStatus::{
    EnumProcessModules, GetModuleBaseNameW, GetModuleInformation, MODULEINFO,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::error::{Error, Result, last_error};
use crate::image::ModuleInfo;

const MAX_MODULES: usize = 4096;
const MODULE_NAME_UNITS: usize = 1024;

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

/// Enumerate loaded modules of the current process.
pub(crate) fn enumerate_modules() -> Result<Vec<ModuleInfo>> {
    // SAFETY: GetCurrentProcess returns the pseudo-handle of the calling process and needs no
    // cleanup.
    let process = unsafe { GetCurrentProcess() };
    let mut capacity = 256usize;
    loop {
        let mut modules = vec![0 as HMODULE; capacity];
        let bytes = u32::try_from(modules.len() * std::mem::size_of::<HMODULE>())
            .map_err(|_| Error::Unavailable("module list size does not fit in u32"))?;
        let mut needed: u32 = 0;
        // SAFETY: `modules` is writable for `bytes` bytes and `needed` is a valid out pointer.
        let ok: BOOL =
            unsafe { EnumProcessModules(process, modules.as_mut_ptr(), bytes, &mut needed) };
        if ok == 0 {
            return Err(last_error("EnumProcessModules"));
        }
        let count = needed as usize / std::mem::size_of::<HMODULE>();
        if count > modules.len() && capacity < MAX_MODULES {
            capacity = count.max(capacity * 2).min(MAX_MODULES);
            continue;
        }
        modules.truncate(count.min(modules.len()));
        let mut infos = Vec::with_capacity(modules.len());
        for module in modules {
            let mut info: MODULEINFO = unsafe {
                // SAFETY: MODULEINFO is a plain C struct; zeroing is a valid initial value for
                // GetModuleInformation to overwrite.
                std::mem::zeroed()
            };
            // SAFETY: `module` is a handle from EnumProcessModules, `info` is valid writable
            // storage of the declared size.
            let ok = unsafe {
                GetModuleInformation(
                    process,
                    module,
                    &mut info,
                    std::mem::size_of::<MODULEINFO>() as u32,
                )
            };
            if ok == 0 {
                continue;
            }
            let name = module_base_name(process, module);
            infos.push(ModuleInfo {
                base: info.lpBaseOfDll as *const u8,
                size: info.SizeOfImage as usize,
                name,
            });
        }
        return Ok(infos);
    }
}

fn module_base_name(process: HANDLE, module: HMODULE) -> String {
    let mut buffer = [0u16; MODULE_NAME_UNITS];
    // SAFETY: the buffer is valid for MODULE_NAME_UNITS UTF-16 units and the module handle
    // came from EnumProcessModules.
    let len =
        unsafe { GetModuleBaseNameW(process, module, buffer.as_mut_ptr(), buffer.len() as u32) };
    let len = (len as usize).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}
