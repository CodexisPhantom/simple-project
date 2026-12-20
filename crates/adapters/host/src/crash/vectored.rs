//! The vectored exception handler (observability.md §3.2).
//!
//! Only static atomics, the preallocated crash state, `WriteFile`, `FlushFileBuffers`,
//! `SetEvent`, `WaitForSingleObject`, `GetCurrentThreadId`, `GetSystemTimeAsFileTime` and
//! `TerminateProcess` are used here. No allocation, lock, formatting macro or loader call runs
//! on this path.
//!
//! This file owns the few hand-written `extern "system"` signatures of the crash subsystem:
//! the VEH callback, the pre-created crash-thread entry and the dynamically resolved
//! `MiniDumpWriteDump` fn type.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use sixm_telemetry::crash::Registers;
use windows_sys::Win32::Foundation::{
    BOOL, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_IN_PAGE_ERROR,
    EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION, EXCEPTION_STACK_OVERFLOW, FILETIME,
    HANDLE,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, MINIDUMP_CALLBACK_INFORMATION, MINIDUMP_EXCEPTION_INFORMATION,
    MINIDUMP_TYPE, MINIDUMP_USER_STREAM_INFORMATION,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, SetEvent, TerminateProcess, WaitForSingleObject,
};

use super::{CRASHED, CrashData, CrashState, STATE, loader_window, write_state_record};

/// Return value telling the OS to continue searching for a handler (ADR-0020).
pub(crate) const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

/// Signature of the `MiniDumpWriteDump` entry point resolved from `dbghelp.dll` at arm time.
pub(crate) type MiniDumpWriteDumpFn = unsafe extern "system" fn(
    HANDLE,
    u32,
    HANDLE,
    MINIDUMP_TYPE,
    *const MINIDUMP_EXCEPTION_INFORMATION,
    *const MINIDUMP_USER_STREAM_INFORMATION,
    *const MINIDUMP_CALLBACK_INFORMATION,
) -> BOOL;

/// Thread entry for the pre-created crash thread (`CreateThread`).
pub(crate) unsafe extern "system" fn crash_thread_entry(parameter: *mut c_void) -> u32 {
    // SAFETY: `parameter` is the leaked CrashState pointer passed to CreateThread at arm and
    // kept alive until this thread has exited.
    unsafe { super::crash_thread_main(parameter) }
}

/// Whether the exception code is one the client crash path owns (observability.md §3.2).
fn is_crash_code(code: i32) -> bool {
    code == EXCEPTION_ACCESS_VIOLATION
        || code == EXCEPTION_ILLEGAL_INSTRUCTION
        || code == EXCEPTION_STACK_OVERFLOW
        || code == EXCEPTION_PRIV_INSTRUCTION
        || code == EXCEPTION_INT_DIVIDE_BY_ZERO
        || code == EXCEPTION_IN_PAGE_ERROR
}

fn registers_from_context(context: &CONTEXT) -> Registers {
    Registers {
        rax: context.Rax,
        rbx: context.Rbx,
        rcx: context.Rcx,
        rdx: context.Rdx,
        rsi: context.Rsi,
        rdi: context.Rdi,
        rbp: context.Rbp,
        rsp: context.Rsp,
        r8: context.R8,
        r15: context.R15,
        rip: context.Rip,
    }
}

fn unix_ms_from_file_time() -> i64 {
    let mut file_time = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `file_time` is a valid out pointer for the duration of the call.
    unsafe {
        GetSystemTimeAsFileTime(&mut file_time);
    }
    let ticks = (u64::from(file_time.dwHighDateTime) << 32) | u64::from(file_time.dwLowDateTime);
    // 1601-01-01 to 1970-01-01 in 100-nanosecond intervals.
    const UNIX_EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    let unix_ticks = ticks.saturating_sub(UNIX_EPOCH_DIFF);
    i64::try_from(unix_ticks / 10_000).unwrap_or(0)
}

/// The `AddVectoredExceptionHandler(1, ...)` callback.
///
/// # Safety
/// Called by the Windows exception dispatcher with a pointer to its `EXCEPTION_POINTERS`
/// for the faulting thread; the pointers stay valid until this function returns.
pub(crate) unsafe extern "system" fn handler(exception_info: *mut EXCEPTION_POINTERS) -> i32 {
    if exception_info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the dispatcher passes a non-null pointer to its live EXCEPTION_POINTERS.
    let pointers = unsafe { *exception_info };
    if pointers.ExceptionRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: ExceptionRecord points to the live exception record of this dispatch.
    let exception_record = unsafe { *pointers.ExceptionRecord };
    if !is_crash_code(exception_record.ExceptionCode) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    let state_ptr = STATE.load(Ordering::Acquire) as *const CrashState;
    if state_ptr.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: STATE is published before the handler is registered and remains valid until
    // the arm guard removes the handler and stops the crash thread.
    let state = unsafe { &*state_ptr };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread = unsafe { GetCurrentThreadId() };

    if CRASHED.swap(true, Ordering::SeqCst) {
        // Only a re-entrant fault on the active faulting thread or the crash thread itself
        // continues searching: waiting for done_event from either would deadlock the handler
        // or the dump writer.
        if thread == state.fault_thread_id.load(Ordering::Acquire)
            || thread == state.crash_thread_id
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // Another thread faulted while the crash thread owns the dump. Wait for it (bounded)
        // instead of letting the default handler terminate mid-dump, then terminate below.
        // SAFETY: done_event is valid; the wait is bounded by CrashPolicy::wait_ms.
        unsafe {
            WaitForSingleObject(state.done_event, state.policy.wait_ms);
        }
    } else {
        state.fault_thread_id.store(thread, Ordering::Release);

        let window = loader_window::is_inside();
        let mut registers = Registers::default();
        if !pointers.ContextRecord.is_null() {
            // SAFETY: ContextRecord points to the live CPU context of the faulting thread.
            let context = unsafe { &*pointers.ContextRecord };
            registers = registers_from_context(context);
        }

        let data = CrashData {
            time_unix_ms: unix_ms_from_file_time(),
            exception: exception_record.ExceptionCode as u32 as u64,
            address: exception_record.ExceptionAddress as usize as u64,
            thread,
            registers,
            loader_lock_window: window,
        };
        // SAFETY: only this handler writes CrashData, and CRASHED guarantees it runs once;
        // the crash thread only reads it after the start event is set.
        unsafe {
            *state.data.get() = data;
        }

        if window {
            // Loader lock is held: write the record only and never signal the dump thread.
            write_state_record(state, &data, Some("skipped_loader_lock"), false);
        } else {
            write_state_record(state, &data, None, false);
            state
                .exception_pointers
                .store(exception_info as usize, Ordering::Release);
            // SAFETY: start_event is a valid event handle created at arm time.
            unsafe {
                SetEvent(state.start_event);
            }
            // SAFETY: done_event is valid; the wait is bounded by CrashPolicy::wait_ms (5 s default).
            unsafe {
                WaitForSingleObject(state.done_event, state.policy.wait_ms);
            }
        }
    }

    // ADR-0020: SixM never resumes execution after a fault in game code. TerminateProcess does
    // not return on success; retrying if it ever fails keeps this handler from returning into
    // game code.
    let exit_code = exception_record.ExceptionCode as u32;
    loop {
        // SAFETY: TerminateProcess ends the current process with the fault's exception code.
        unsafe {
            TerminateProcess(GetCurrentProcess(), exit_code);
        }
    }
}
