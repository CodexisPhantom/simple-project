//! `MiniDumpWriteDump` binding, dump type and free-space guard (observability.md §3.3).

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FreeLibrary, GENERIC_READ, GENERIC_WRITE, HANDLE, HMODULE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_DISPOSITION_FLAG_ON_CLOSE,
    FILE_DISPOSITION_INFO_EX, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileDispositionInfoEx, FlushFileBuffers, GetDiskFreeSpaceExW, GetFileSizeEx,
    SetEndOfFile, SetFileInformationByHandle, SetFilePointerEx, WriteFile,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, MiniDumpNormal,
    MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::vectored::MiniDumpWriteDumpFn;
use crate::error::{Result, last_error};
use crate::ffi;

/// Dump type of observability.md §3.3.
pub const DUMP_TYPE: MINIDUMP_TYPE =
    MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules;

/// The `DELETE` access right needed to clear `FILE_FLAG_DELETE_ON_CLOSE`.
const DELETE_ACCESS: u32 = 0x0001_0000;

/// Outcome of the dump attempt recorded in `dump=...` (observability.md §3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpResult {
    /// The dump was written; the value is its final size in bytes.
    Written {
        /// Final size of the `.dmp` file in bytes.
        bytes: u64,
    },
    /// The dump was skipped because `SIXM_DUMP=0` disabled minidumps.
    Disabled,
    /// Free space was below the configured floor.
    SkippedNoSpace,
    /// `MiniDumpWriteDump` rejected the requested dump type.
    SkippedTypeUnsupported,
    /// The dump failed with a Win32 error code.
    Failed(u32),
}

impl DumpResult {
    /// Format the `dump=` value into `out`, returning its byte length.
    pub fn format(self, path: &str, out: &mut [u8]) -> usize {
        match self {
            Self::Written { bytes } => {
                let len = copy_into(out, 0, b"written path=");
                let len = len + copy_utf8_into(out, len, path);
                let len = len + copy_into(out, len, b" bytes=");
                len + decimal_into(out, len, bytes)
            }
            Self::Disabled => copy_into(out, 0, b"skipped_disabled"),
            Self::SkippedNoSpace => copy_into(out, 0, b"skipped_no_space"),
            Self::SkippedTypeUnsupported => copy_into(out, 0, b"skipped_type_unsupported"),
            Self::Failed(code) => {
                let len = copy_into(out, 0, b"failed:");
                len + decimal_into(out, len, u64::from(code))
            }
        }
    }
}

fn copy_into(out: &mut [u8], offset: usize, bytes: &[u8]) -> usize {
    let available = out.len().saturating_sub(offset);
    let count = bytes.len().min(available);
    out[offset..offset + count].copy_from_slice(&bytes[..count]);
    count
}

fn copy_utf8_into(out: &mut [u8], offset: usize, text: &str) -> usize {
    let available = out.len().saturating_sub(offset);
    let mut count = text.len().min(available);
    while count > 0 && !text.is_char_boundary(count) {
        count -= 1;
    }
    out[offset..offset + count].copy_from_slice(&text.as_bytes()[..count]);
    count
}

fn decimal_into(out: &mut [u8], offset: usize, mut value: u64) -> usize {
    if value == 0 {
        return copy_into(out, offset, b"0");
    }
    let mut digits = [0u8; 20];
    let mut count = 0usize;
    while value != 0 {
        digits[count] = b'0' + (value % 10) as u8;
        value /= 10;
        count += 1;
    }
    let mut written = 0usize;
    for index in (0..count).rev() {
        written += copy_into(out, offset + written, &digits[index..=index]);
    }
    written
}

/// Resolve `MiniDumpWriteDump` from the system `dbghelp.dll` at arm time.
pub fn resolve_mini_dump_write_dump() -> Result<(HMODULE, MiniDumpWriteDumpFn)> {
    let name = ffi::wide("dbghelp.dll");
    // SAFETY: `name` is a valid NUL-terminated UTF-16 string; LoadLibraryW returns null on failure.
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    if module == 0 {
        return Err(last_error("LoadLibraryW(dbghelp.dll)"));
    }
    // SAFETY: `module` is a live module handle and the export name is NUL-terminated.
    let function = unsafe { GetProcAddress(module, c"MiniDumpWriteDump".as_ptr() as *const u8) };
    let Some(function) = function else {
        let error = last_error("GetProcAddress(MiniDumpWriteDump)");
        // SAFETY: the module was loaded by this call and is no longer needed.
        unsafe {
            FreeLibrary(module);
        }
        return Err(error);
    };
    // SAFETY: GetProcAddress for MiniDumpWriteDump returns a function with the documented
    // Win32 signature; FARPROC and MiniDumpWriteDumpFn are function pointers of equal size.
    let typed: MiniDumpWriteDumpFn = unsafe { std::mem::transmute(function) };
    Ok((module, typed))
}

/// Create the pre-opened dump file, prove it writable with a 4 KiB test write, and leave it
/// empty. The handle carries `FILE_FLAG_DELETE_ON_CLOSE` so an unused or skipped dump never
/// leaves a `.dmp` behind; [`DumpWriter::write_mini_dump`] clears the delete disposition after a
/// successful write.
pub fn prepare_dump_file(path_wide: &[u16]) -> Result<HANDLE> {
    // SAFETY: `path_wide` is NUL-terminated; all pointer arguments are null or valid for the
    // duration of the call; CREATE_ALWAYS creates or truncates the file, with delete-on-close.
    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | DELETE_ACCESS,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null_mut(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE,
            0,
        )
    };
    if !ffi::is_valid_handle(handle) {
        return Err(last_error("CreateFileW(dump)"));
    }

    let probe = [0u8; 4096];
    let mut written = 0u32;
    // SAFETY: `handle` is open for writing, `probe` is a readable 4 KiB buffer and
    // `written` is a valid out pointer.
    let ok = unsafe {
        WriteFile(
            handle,
            probe.as_ptr(),
            probe.len() as u32,
            &mut written,
            null_mut(),
        )
    };
    if ok == 0 || written as usize != probe.len() {
        let error = last_error("WriteFile(dump probe)");
        close_handle(handle);
        return Err(error);
    }
    // SAFETY: `handle` is a valid file handle opened with write access.
    let ok = unsafe { SetFilePointerEx(handle, 0, null_mut(), FILE_BEGIN) };
    if ok == 0 {
        let error = last_error("SetFilePointerEx(dump probe)");
        close_handle(handle);
        return Err(error);
    }
    // SAFETY: `handle` is positioned at offset 0 and is writable; truncating to the current
    // position proves the empty file and leaves no probe bytes in a crash dump.
    let ok = unsafe { SetEndOfFile(handle) };
    if ok == 0 {
        let error = last_error("SetEndOfFile(dump probe)");
        close_handle(handle);
        return Err(error);
    }
    Ok(handle)
}

fn close_handle(handle: HANDLE) {
    // SAFETY: the caller passes an owned handle and transfers ownership to this close.
    unsafe {
        CloseHandle(handle);
    }
}

/// Whether the volume holding `directory_wide` has at least `floor_mb` MiB free.
pub fn has_free_space(directory_wide: &[u16], floor_mb: u64) -> bool {
    let mut available = 0u64;
    // SAFETY: `directory_wide` is NUL-terminated and `available` is a valid out pointer;
    // the other two out pointers are optional and null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            directory_wide.as_ptr(),
            &mut available,
            null_mut(),
            null_mut(),
        )
    };
    let floor_bytes = floor_mb.saturating_mul(1024 * 1024);
    ok != 0 && available >= floor_bytes
}

/// Backend that writes a minidump once the switch and free-space guard allow it.
///
/// Production uses [`SystemDumpWriter`] over the `MiniDumpWriteDump` pointer resolved at arm
/// time; tests substitute a fake writer to count calls without touching the filesystem.
pub trait DumpWriter {
    /// Write the minidump to `dump_handle`.
    ///
    /// # Safety
    /// `dump_handle` must be a valid file handle opened for writing, and
    /// `exception_pointers` must point to a live `EXCEPTION_POINTERS` for `thread_id` until
    /// this method returns.
    unsafe fn write_mini_dump(
        &self,
        dump_handle: HANDLE,
        process_id: u32,
        thread_id: u32,
        exception_pointers: *mut EXCEPTION_POINTERS,
    ) -> DumpResult;
}

/// The real `MiniDumpWriteDump` backend, bound to the pointer resolved at arm time.
pub struct SystemDumpWriter {
    function: MiniDumpWriteDumpFn,
}

impl SystemDumpWriter {
    /// Wrap the `MiniDumpWriteDump` function pointer resolved at arm time.
    pub fn new(function: MiniDumpWriteDumpFn) -> Self {
        Self { function }
    }
}

impl DumpWriter for SystemDumpWriter {
    unsafe fn write_mini_dump(
        &self,
        dump_handle: HANDLE,
        process_id: u32,
        thread_id: u32,
        exception_pointers: *mut EXCEPTION_POINTERS,
    ) -> DumpResult {
        let exception_info = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: thread_id,
            ExceptionPointers: exception_pointers,
            ClientPointers: 0,
        };
        // SAFETY: the function pointer was resolved from dbghelp.dll at arm time; the process
        // handle is the pseudo-handle for the current process; `dump_handle` is open for writing;
        // the exception info describes the faulting thread and stays alive while the handler waits.
        let ok = unsafe {
            (self.function)(
                GetCurrentProcess(),
                process_id,
                dump_handle,
                DUMP_TYPE,
                &exception_info,
                null_mut(),
                null_mut(),
            )
        };
        if ok == 0 {
            let code = ffi::last_error_code();
            return if code == ERROR_INVALID_PARAMETER {
                DumpResult::SkippedTypeUnsupported
            } else {
                DumpResult::Failed(code)
            };
        }

        // Clear the delete-on-close disposition now that a real dump exists, so process
        // termination keeps the file; a skipped or failed dump is auto-deleted when the handle
        // closes. FileDispositionInfoEx replaces the disposition set by FILE_FLAG_DELETE_ON_CLOSE;
        // an ON_CLOSE-only disposition without the DELETE flag leaves the file in place.
        let disposition = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
        };
        // SAFETY: `dump_handle` is a valid handle with DELETE access and the
        // FILE_DISPOSITION_INFO_EX struct is valid for its documented size.
        let ok = unsafe {
            SetFileInformationByHandle(
                dump_handle,
                FileDispositionInfoEx,
                (&disposition as *const FILE_DISPOSITION_INFO_EX).cast::<c_void>(),
                std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if ok == 0 {
            return DumpResult::Failed(ffi::last_error_code());
        }

        let mut bytes = 0i64;
        // SAFETY: `dump_handle` is a valid file handle and `bytes` is a valid out pointer.
        let ok = unsafe { GetFileSizeEx(dump_handle, &mut bytes) };
        if ok == 0 {
            return DumpResult::Failed(ffi::last_error_code());
        }
        // SAFETY: `dump_handle` is a valid file handle opened for writing.
        let ok = unsafe { FlushFileBuffers(dump_handle) };
        if ok == 0 {
            return DumpResult::Failed(ffi::last_error_code());
        }
        DumpResult::Written {
            bytes: u64::try_from(bytes.max(0)).unwrap_or(0),
        }
    }
}

/// Inputs to one guarded dump attempt.
pub struct DumpRequest<'a> {
    /// Whether the `SIXM_DUMP` switch allows a minidump.
    pub dump_enabled: bool,
    /// Pre-opened dump file handle from arm time.
    pub dump_handle: HANDLE,
    /// Current process id passed to `MiniDumpWriteDump`.
    pub process_id: u32,
    /// Faulting thread id passed to `MiniDumpWriteDump`.
    pub thread_id: u32,
    /// Live exception pointers for the faulting thread.
    pub exception_pointers: *mut EXCEPTION_POINTERS,
    /// NUL-terminated dump directory for the free-space check.
    pub directory_wide: &'a [u16],
    /// Minimum free space on the dump volume, in MiB.
    pub free_space_floor_mb: u64,
}

/// Apply the `SIXM_DUMP` switch and free-space guard, then call `writer`.
///
/// # Safety
/// `request.dump_handle` must be a valid writable file handle and
/// `request.exception_pointers` must point to a live `EXCEPTION_POINTERS` for
/// `request.thread_id` whenever `writer` is called.
pub unsafe fn run_dump<W: DumpWriter>(writer: &W, request: &DumpRequest<'_>) -> DumpResult {
    if !request.dump_enabled {
        return DumpResult::Disabled;
    }
    if !has_free_space(request.directory_wide, request.free_space_floor_mb) {
        return DumpResult::SkippedNoSpace;
    }
    // SAFETY: the caller upholds the handle and exception-pointer requirements above.
    unsafe {
        writer.write_mini_dump(
            request.dump_handle,
            request.process_id,
            request.thread_id,
            request.exception_pointers,
        )
    }
}
