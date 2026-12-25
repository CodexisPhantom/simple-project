//! Client crash handling: pre-created record buffer, vectored handler, crash thread and dump
//! (observability.md §3). The spike root [`loader_window`] is also here.
//!
//! `arm_crash_handling` prepares every resource before a fault exists: the crash-record file
//! handle, the pre-opened dump file handle, the `MiniDumpWriteDump` function pointer, the crash
//! thread, the vectored exception handler and the unhandled-exception filter. Both then only read
//! atomics and preallocated buffers and call the Win32 functions whitelisted in §3.2. The handler
//! takes faults in our own module, the filter those elsewhere that nobody handled (ADR-0020).

pub mod dump;
pub mod loader_window;
pub mod vectored;

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use sixm_common::logging::LoggingGuard;
use sixm_telemetry::crash::record::{self, Fields, RECORD_CAP, Registers};
use sixm_telemetry::paths::{self, Role};
use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FlushFileBuffers, SetEndOfFile, SetFilePointerEx, WriteFile,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateEventW, CreateThread, GetCurrentProcess, INFINITE, ResumeThread,
    SetEvent, TerminateThread, WaitForSingleObject,
};

use crate::error::{Error, Result, last_error};
use crate::ffi;
use crate::status;

static STATE: AtomicUsize = AtomicUsize::new(0);
static CRASHED: AtomicBool = AtomicBool::new(false);
static ARMED: AtomicBool = AtomicBool::new(false);

/// Crash-handling policy (observability.md §3.3 and P2 of the implementation plan).
#[derive(Clone, Debug)]
pub struct CrashPolicy {
    /// Directory receiving the crash record and the `.dmp` file.
    pub dump_dir: PathBuf,
    /// Dump size budget in bytes (30 MB initial; recorded against in the spike result).
    pub max_dump_bytes: u64,
    /// Maximum wait for the crash thread in the handler, in milliseconds (5 s).
    pub wait_ms: u32,
    /// Minimum free space on the dump volume, in MiB (100 MiB).
    pub free_space_floor_mb: u64,
    /// Whether minidumps are enabled; `SIXM_DUMP=0` turns this off while keeping the record.
    pub dump_enabled: bool,
}

impl Default for CrashPolicy {
    fn default() -> Self {
        Self {
            dump_dir: paths::dump_dir(Role::Client),
            max_dump_bytes: 30 * 1024 * 1024,
            wait_ms: 5_000,
            free_space_floor_mb: 100,
            dump_enabled: true,
        }
    }
}

/// Preallocated per-fault fields filled by the handler before signalling the crash thread.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CrashData {
    pub(crate) time_unix_ms: i64,
    pub(crate) exception: u64,
    pub(crate) address: u64,
    pub(crate) thread: u32,
    pub(crate) registers: Registers,
    pub(crate) loader_lock_window: bool,
}

/// Everything the handler and the crash thread need, prepared at arm time.
pub(crate) struct CrashState {
    pub(crate) policy: CrashPolicy,
    pub(crate) pid: u32,
    pub(crate) dll_version: String,
    pub(crate) module_base: u64,
    pub(crate) module_size: u64,
    pub(crate) module_name: String,
    pub(crate) dump_path_display: String,
    pub(crate) dump_dir_wide: Vec<u16>,
    pub(crate) record_handle: HANDLE,
    pub(crate) dump_handle: HANDLE,
    pub(crate) dbghelp_module: HMODULE,
    pub(crate) mini_dump: Option<vectored::MiniDumpWriteDumpFn>,
    pub(crate) start_event: HANDLE,
    pub(crate) done_event: HANDLE,
    pub(crate) crash_thread: HANDLE,
    pub(crate) crash_thread_id: u32,
    pub(crate) shutdown: AtomicBool,
    pub(crate) exception_pointers: AtomicUsize,
    pub(crate) fault_thread_id: AtomicU32,
    pub(crate) data: std::cell::UnsafeCell<CrashData>,
    pub(crate) record_buffer: std::cell::UnsafeCell<[u8; RECORD_CAP]>,
    pub(crate) log_guard: Option<Arc<LoggingGuard>>,
}

impl CrashState {
    /// Whether `address` is code or data of the module this crate is linked into.
    pub(crate) fn owns(&self, address: u64) -> bool {
        address >= self.module_base && address - self.module_base < self.module_size
    }
}

/// Keeps the crash handler and crash thread alive until dropped.
pub struct ArmGuard {
    veh_handle: *mut c_void,
}

impl Drop for ArmGuard {
    fn drop(&mut self) {
        ARMED.store(false, Ordering::Release);
        vectored::restore_filter();
        // SAFETY: veh_handle is the non-null handle returned by AddVectoredExceptionHandler.
        unsafe {
            RemoveVectoredExceptionHandler(self.veh_handle);
        }
        let state_ptr = STATE.swap(0, Ordering::AcqRel) as *mut CrashState;
        if state_ptr.is_null() {
            return;
        }
        // SAFETY: state_ptr came from Box::into_raw in arm_crash_handling and the handler is
        // removed, but the crash thread may still hold a shared reference to CrashState. Read
        // only through raw pointers until that thread has exited.
        let (start_event, crash_thread, shutdown) = unsafe {
            (
                std::ptr::addr_of!((*state_ptr).start_event).read(),
                std::ptr::addr_of!((*state_ptr).crash_thread).read(),
                std::ptr::addr_of!((*state_ptr).shutdown),
            )
        };
        // SAFETY: all three fields live in the state while the crash thread may still run; the
        // shutdown flag and start event wake it and the wait is bounded.
        let wait = unsafe {
            (*shutdown).store(true, Ordering::Release);
            SetEvent(start_event);
            WaitForSingleObject(crash_thread, 5_000)
        };
        if wait != WAIT_OBJECT_0 {
            // The crash thread may still be inside MiniDumpWriteDump and using the state, its
            // handles and dbghelp.dll. Leak the state and handles instead of freeing them under
            // a live thread; the process is exiting and the OS reclaims them.
            return;
        }
        // SAFETY: the crash thread has exited and was the last user of CrashState, so the leaked
        // Box is uniquely owned again.
        let state = unsafe { Box::from_raw(state_ptr) };
        close_handle(state.crash_thread);
        close_handle(state.start_event);
        close_handle(state.done_event);
        close_handle(state.record_handle);
        // dump_handle uses FILE_FLAG_DELETE_ON_CLOSE and was never cleared without a crash;
        // closing it removes the empty `.dmp`.
        close_handle(state.dump_handle);
        if state.dbghelp_module != 0 {
            // SAFETY: dbghelp_module was loaded by resolve_mini_dump_write_dump at arm.
            unsafe {
                FreeLibrary(state.dbghelp_module);
            }
        }
    }
}

/// Cleans up resources while `arm_crash_handling` is still building the crash state.
struct ArmCleanup {
    record_handle: HANDLE,
    dump_handle: HANDLE,
    dbghelp_module: HMODULE,
    start_event: HANDLE,
    done_event: HANDLE,
    state: *mut CrashState,
    veh: *mut c_void,
    thread: HANDLE,
}

impl ArmCleanup {
    fn new() -> Self {
        Self {
            record_handle: 0,
            dump_handle: 0,
            dbghelp_module: 0,
            start_event: 0,
            done_event: 0,
            state: null_mut(),
            veh: null_mut(),
            thread: 0,
        }
    }

    fn disarm(&mut self) {
        self.record_handle = 0;
        self.dump_handle = 0;
        self.dbghelp_module = 0;
        self.start_event = 0;
        self.done_event = 0;
        self.state = null_mut();
        self.veh = null_mut();
        self.thread = 0;
    }
}

impl Drop for ArmCleanup {
    fn drop(&mut self) {
        if !self.veh.is_null() {
            // SAFETY: veh is the handle returned by AddVectoredExceptionHandler for this build.
            unsafe {
                RemoveVectoredExceptionHandler(self.veh);
            }
        }
        if self.thread != 0 {
            // SAFETY: the thread was created suspended and never resumed on this failure path,
            // so it never ran its entry point or referenced the state. Terminating it prevents a
            // dormant thread from outliving the freed state.
            unsafe {
                let _ = TerminateThread(self.thread, 1);
            }
            close_handle(self.thread);
        }
        if self.state.is_null() {
            release_resources(
                self.record_handle,
                self.dump_handle,
                self.start_event,
                self.done_event,
                self.dbghelp_module,
            );
            return;
        }
        // SAFETY: state came from Box::into_raw and the handler is removed; the crash thread was
        // never resumed or is terminated above, so no other user remains.
        let state = unsafe { Box::from_raw(self.state) };
        release_resources(
            state.record_handle,
            state.dump_handle,
            state.start_event,
            state.done_event,
            state.dbghelp_module,
        );
    }
}

fn release_resources(
    record_handle: HANDLE,
    dump_handle: HANDLE,
    start_event: HANDLE,
    done_event: HANDLE,
    dbghelp_module: HMODULE,
) {
    close_handle(record_handle);
    close_handle(dump_handle);
    close_handle(start_event);
    close_handle(done_event);
    if dbghelp_module != 0 {
        // SAFETY: dbghelp_module was loaded by resolve_mini_dump_write_dump for this arm.
        unsafe {
            FreeLibrary(dbghelp_module);
        }
    }
}

/// Arm the vectored exception handler, the unhandled-exception filter, crash thread and pre-opened crash record and dump.
pub fn arm_crash_handling(policy: CrashPolicy) -> Result<ArmGuard> {
    arm_crash_handling_with_log(policy, None)
}

pub(crate) fn arm_crash_handling_with_log(
    policy: CrashPolicy,
    log_guard: Option<Arc<LoggingGuard>>,
) -> Result<ArmGuard> {
    if STATE.load(Ordering::Acquire) != 0 {
        return Err(Error::AlreadyArmed);
    }
    std::fs::create_dir_all(&policy.dump_dir)?;

    let pid = std::process::id();
    let start_unix = unix_seconds_now();
    let record_path =
        policy
            .dump_dir
            .join(paths::dump_file_name(Role::Client, pid, start_unix, "txt"));
    let dump_path =
        policy
            .dump_dir
            .join(paths::dump_file_name(Role::Client, pid, start_unix, "dmp"));
    let record_path_wide = ffi::wide_path(&record_path);
    let dump_path_display = dump_path.to_string_lossy().into_owned();
    let dump_path_wide = ffi::wide_path(&dump_path);
    let dump_dir_wide = ffi::wide_path(&policy.dump_dir);

    let mut cleanup = ArmCleanup::new();
    cleanup.record_handle = create_record_file(&record_path_wide)?;
    let mini_dump = if policy.dump_enabled {
        cleanup.dump_handle = dump::prepare_dump_file(&dump_path_wide)?;
        let (dbghelp_module, mini_dump) = dump::resolve_mini_dump_write_dump()?;
        cleanup.dbghelp_module = dbghelp_module;
        Some(mini_dump)
    } else {
        None
    };
    cleanup.start_event = create_event()?;
    cleanup.done_event = create_event()?;
    let (module_base, module_size, module_name) = self_module_range()?;

    let state = Box::new(CrashState {
        policy,
        pid,
        dll_version: env!("CARGO_PKG_VERSION").to_owned(),
        module_base,
        module_size,
        module_name,
        dump_path_display,
        dump_dir_wide,
        record_handle: cleanup.record_handle,
        dump_handle: cleanup.dump_handle,
        dbghelp_module: cleanup.dbghelp_module,
        mini_dump,
        start_event: cleanup.start_event,
        done_event: cleanup.done_event,
        crash_thread: 0,
        crash_thread_id: 0,
        shutdown: AtomicBool::new(false),
        exception_pointers: AtomicUsize::new(0),
        fault_thread_id: AtomicU32::new(0),
        data: std::cell::UnsafeCell::new(CrashData::default()),
        record_buffer: std::cell::UnsafeCell::new([0u8; RECORD_CAP]),
        log_guard,
    });
    let state_ptr = Box::into_raw(state);
    cleanup.state = state_ptr;

    // Create the crash thread suspended so crash_thread and crash_thread_id are written with
    // exclusive access to the state before any handler or thread can observe it.
    // CreateThread(CREATE_SUSPENDED) does not deliver DLL_THREAD_ATTACH until ResumeThread,
    // after the handler is installed.
    let mut crash_thread_id = 0u32;
    // SAFETY: the crash thread entry is a valid callback for CreateThread; state_ptr is valid
    // and no other thread uses it yet; `crash_thread_id` is a valid out pointer.
    let thread = unsafe {
        CreateThread(
            null_mut(),
            0,
            Some(vectored::crash_thread_entry),
            state_ptr.cast::<c_void>(),
            CREATE_SUSPENDED,
            &mut crash_thread_id,
        )
    };
    if thread == 0 {
        return Err(last_error("CreateThread(crash)"));
    }
    cleanup.thread = thread;
    // SAFETY: the thread is suspended and no handler is installed yet, so state_ptr is
    // uniquely owned and no other thread holds a reference to the state.
    unsafe {
        std::ptr::addr_of_mut!((*state_ptr).crash_thread).write(thread);
        std::ptr::addr_of_mut!((*state_ptr).crash_thread_id).write(crash_thread_id);
    }
    CRASHED.store(false, Ordering::SeqCst);
    STATE.store(state_ptr as usize, Ordering::Release);
    // SAFETY: the handler function is a valid VEH callback for AddVectoredExceptionHandler.
    let veh = unsafe { AddVectoredExceptionHandler(1, Some(vectored::handler)) };
    if veh.is_null() {
        let error = last_error("AddVectoredExceptionHandler");
        STATE.store(0, Ordering::Release);
        return Err(error);
    }
    cleanup.veh = veh;
    ARMED.store(true, Ordering::Release);
    // SAFETY: thread is the suspended crash thread handle from CreateThread and its entry
    // argument is the fully initialised state. Resuming it delivers DLL_THREAD_ATTACH under
    // the installed handler, which catches a DllMain fault with loader_lock_window=1.
    let previous = unsafe { ResumeThread(thread) };
    if previous == u32::MAX {
        let error = last_error("ResumeThread(crash)");
        ARMED.store(false, Ordering::Release);
        STATE.store(0, Ordering::Release);
        return Err(error);
    }
    cleanup.disarm();
    vectored::install_filter();
    Ok(ArmGuard { veh_handle: veh })
}

/// Whether the vectored handler and crash thread are armed.
pub fn is_armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// The on-demand developer fault: raises `EXCEPTION_ACCESS_VIOLATION` in our own code.
#[inline(never)]
pub fn raise_access_violation() -> ! {
    // SAFETY: deliberate null write so the OS raises EXCEPTION_ACCESS_VIOLATION at this
    // address inside SixM code; the spike handler owns this exception and lets the process die.
    unsafe {
        std::ptr::write_volatile(std::ptr::null_mut::<u8>(), 0xA5);
    }
    std::process::abort()
}

/// Records `fields` into the preallocated buffer and writes it through the pre-opened handle.
///
/// Called by the handler (rewind = false, initial buffered contents at offset 0) and by the
/// crash thread (rewind = true, to replace the initial record with the dump outcome).
pub(crate) fn write_state_record(
    state: &CrashState,
    data: &CrashData,
    dump_value: Option<&str>,
    rewind: bool,
) -> usize {
    let (module, rva) = if state.owns(data.address) {
        (
            Some(state.module_name.as_str()),
            Some(data.address - state.module_base),
        )
    } else {
        (None, None)
    };
    let fields = Fields {
        time_unix_ms: Some(data.time_unix_ms),
        role: Some(Role::Client),
        pid: Some(state.pid),
        dll_version: Some(state.dll_version.as_str()),
        host_profile: Some(crate::profile::active().name),
        phase: Some(status::current_phase_str()),
        loader_lock_window: Some(data.loader_lock_window),
        exception: Some(data.exception),
        address: Some(data.address),
        module,
        rva,
        thread: Some(data.thread),
        registers: Some(data.registers),
        dump: dump_value,
        ..Fields::default()
    };
    // SAFETY: the buffer is preallocated in the crash state; the handler and crash thread
    // touch it sequentially (the handler finishes writing before signalling the crash thread).
    let len = {
        // SAFETY: no other reference to the record buffer exists while this mutable borrow is live.
        let buffer = unsafe { &mut *state.record_buffer.get() };
        record::format_record(&fields, buffer)
    };
    // SAFETY: the buffer was just filled with `len` valid bytes and no mutable reference remains.
    let buffer = unsafe { &*state.record_buffer.get() };
    write_record_handle(state.record_handle, &buffer[..len], rewind);
    len
}

fn write_record_handle(handle: HANDLE, bytes: &[u8], rewind: bool) {
    if rewind {
        // SAFETY: handle is the open crash-record handle; the file pointer is moved to 0.
        unsafe {
            SetFilePointerEx(handle, 0, null_mut(), FILE_BEGIN);
        }
    }
    let mut written = 0u32;
    // SAFETY: handle is valid, `bytes` is readable for its length, and `written` is valid.
    let ok = unsafe {
        WriteFile(
            handle,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            null_mut(),
        )
    };
    if ok != 0 {
        if rewind {
            // SAFETY: the handle is writable and rewind truncates any stale suffix.
            unsafe {
                SetEndOfFile(handle);
            }
        }
        // SAFETY: handle is a valid file handle opened for writing.
        unsafe {
            FlushFileBuffers(handle);
        }
    }
}

fn create_record_file(path_wide: &[u16]) -> Result<HANDLE> {
    // SAFETY: path_wide is NUL-terminated; null security attributes and template handle;
    // CREATE_ALWAYS creates or truncates the record file.
    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            windows_sys::Win32::Foundation::GENERIC_READ
                | windows_sys::Win32::Foundation::GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null_mut(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            0,
        )
    };
    if !ffi::is_valid_handle(handle) {
        return Err(last_error("CreateFileW(record)"));
    }
    Ok(handle)
}

fn create_event() -> Result<HANDLE> {
    // SAFETY: auto-reset event with no name; both pointer arguments are null.
    let handle = unsafe { CreateEventW(null_mut(), 0, 0, null_mut()) };
    if handle == 0 {
        return Err(last_error("CreateEventW"));
    }
    Ok(handle)
}

fn close_handle(handle: HANDLE) {
    if ffi::is_valid_handle(handle) {
        // SAFETY: the caller transfers ownership of a valid handle to this close.
        unsafe {
            CloseHandle(handle);
        }
    }
}

fn self_module_anchor() {}

fn self_module_range() -> Result<(u64, u64, String)> {
    let mut module: HMODULE = 0;
    let anchor = self_module_anchor as *const () as *const u16;
    // SAFETY: FROM_ADDRESS asks for the module containing our own function address; the
    // UNCHANGED_REFCOUNT flag means no reference count changes; `module` is a valid out pointer.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            anchor,
            &mut module,
        )
    };
    if ok == 0 {
        return Err(last_error("GetModuleHandleExW(self)"));
    }
    let mut info = MODULEINFO {
        lpBaseOfDll: null_mut(),
        SizeOfImage: 0,
        EntryPoint: null_mut(),
    };
    // SAFETY: module is our loaded module, info is a valid MODULEINFO out pointer of the
    // documented size, and GetCurrentProcess returns the current process pseudo-handle.
    let ok = unsafe {
        K32GetModuleInformation(
            GetCurrentProcess(),
            module,
            &mut info,
            std::mem::size_of::<MODULEINFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_error("K32GetModuleInformation(self)"));
    }
    let path = ffi::module_path(module);
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or(path);
    Ok((
        info.lpBaseOfDll as usize as u64,
        u64::from(info.SizeOfImage),
        name,
    ))
}

fn unix_seconds_now() -> u64 {
    use sixm_telemetry::{Clock, SystemClock};
    u64::try_from(SystemClock.unix_ms() / 1_000).unwrap_or(0)
}

/// Crash-thread body shared with the `CreateThread` entry in [`vectored`].
///
/// # Safety
/// `parameter` must be a non-null pointer to the leaked [`CrashState`] passed to `CreateThread`
/// at arm time that stays alive and unaliased until this function returns.
pub(crate) unsafe fn crash_thread_main(parameter: *mut c_void) -> u32 {
    // SAFETY: the caller guarantees `parameter` points to the leaked CrashState, which stays
    // alive until this thread has exited.
    let state = unsafe { &*(parameter as *const CrashState) };
    // SAFETY: start_event is a valid auto-reset event handle created at arm.
    let wait = unsafe { WaitForSingleObject(state.start_event, INFINITE) };
    if wait != 0 {
        return 1;
    }
    if state.shutdown.load(Ordering::Acquire) {
        return 0;
    }
    let exception_pointers =
        state.exception_pointers.load(Ordering::Acquire) as *mut EXCEPTION_POINTERS;
    let thread_id = state.fault_thread_id.load(Ordering::Acquire);
    // SAFETY: the handler wrote CrashData before SetEvent and is waiting on done_event.
    let data = unsafe { *state.data.get() };

    log_crash_error(state, &data);

    let result = match state.mini_dump {
        Some(function) => {
            let writer = dump::SystemDumpWriter::new(function);
            // SAFETY: dump_handle is the handle pre-opened at arm; exception_pointers is the
            // live EXCEPTION_POINTERS of the faulting thread, which waits on done_event until
            // this returns.
            let request = dump::DumpRequest {
                dump_enabled: state.policy.dump_enabled,
                dump_handle: state.dump_handle,
                process_id: state.pid,
                thread_id,
                exception_pointers,
                directory_wide: &state.dump_dir_wide,
                free_space_floor_mb: state.policy.free_space_floor_mb,
            };
            // SAFETY: state.dump_handle and exception_pointers come from arm and the handler;
            // the handler waits on done_event while this runs.
            unsafe { dump::run_dump(&writer, &request) }
        }
        None => dump::DumpResult::Disabled,
    };
    finish_crash_outcome(state, &data, result);
    // SAFETY: done_event is a valid event handle created at arm.
    unsafe {
        SetEvent(state.done_event);
    }
    0
}

fn log_crash_error(state: &CrashState, data: &CrashData) {
    let exception = format!("0x{:08X}", data.exception as u32);
    // Logged before run_dump so the line survives a hung MiniDumpWriteDump; when dumps are
    // disabled no `.dmp` file exists to name.
    let dump_path = if state.mini_dump.is_some() {
        state.dump_path_display.as_str()
    } else {
        "skipped_disabled"
    };
    tracing::error!(
        exception = %exception,
        dump_path = %dump_path,
        "sixm client crash"
    );
    if let Some(guard) = &state.log_guard {
        guard.flush();
    }
}

pub(crate) fn finish_crash_outcome(state: &CrashState, data: &CrashData, result: dump::DumpResult) {
    let mut outcome_buffer = [0u8; 1024];
    let len = result.format(&state.dump_path_display, &mut outcome_buffer);
    let outcome = std::str::from_utf8(&outcome_buffer[..len]).unwrap_or("failed:0");
    write_state_record(state, data, Some(outcome), true);
}

#[cfg(test)]
mod tests {
    use super::{
        ArmGuard, CrashData, CrashPolicy, CrashState, arm_crash_handling,
        arm_crash_handling_with_log, close_handle, dump, finish_crash_outcome, loader_window,
        raise_access_violation, vectored,
    };
    use crate::config::{DUMP_ENV, HostConfig};
    use crate::ffi;
    use sixm_common::{LogSettings, Role, logging};
    use sixm_telemetry::crash::record::RECORD_CAP;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitStatus};
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER,
        SEM_NOGPFAULTERRORBOX, SetErrorMode, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
    };

    /// A busy test machine took more than the 5 s a player waits for a dump.
    const SLOW_DUMP_MS: u32 = 60_000;
    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct FakeDumpWriter {
        calls: Cell<usize>,
        result: dump::DumpResult,
    }

    impl FakeDumpWriter {
        fn new(result: dump::DumpResult) -> Self {
            Self {
                calls: Cell::new(0),
                result,
            }
        }

        fn calls(&self) -> usize {
            self.calls.get()
        }
    }

    impl dump::DumpWriter for FakeDumpWriter {
        unsafe fn write_mini_dump(
            &self,
            _dump_handle: HANDLE,
            _process_id: u32,
            _thread_id: u32,
            _exception_pointers: *mut EXCEPTION_POINTERS,
        ) -> dump::DumpResult {
            self.calls.set(self.calls.get() + 1);
            self.result
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sixm-host-crash-{tag}-{}-{id}", std::process::id()))
    }

    fn only_file_with_extension(dir: &Path, extension: &str) -> PathBuf {
        let entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read dump dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some(extension))
            .collect();
        assert_eq!(
            entries.len(),
            1,
            "expected one .{extension} file: {entries:?}"
        );
        entries[0].clone()
    }

    fn dmp_files(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("dmp"))
            .collect()
    }

    fn test_state(dir: &Path, policy: CrashPolicy) -> CrashState {
        let record_handle = super::create_record_file(&ffi::wide_path(&dir.join("record.txt")))
            .expect("create record file");
        CrashState {
            policy,
            pid: 4242,
            dll_version: "0.1.0".to_owned(),
            module_base: 0x1_0000,
            module_size: 0x1_0000,
            module_name: "sixm_host_test.dll".to_owned(),
            dump_path_display: dir.join("client-4242-0.dmp").to_string_lossy().into_owned(),
            dump_dir_wide: ffi::wide_path(dir),
            record_handle,
            dump_handle: 0,
            dbghelp_module: 0,
            mini_dump: None,
            start_event: 0,
            done_event: 0,
            crash_thread: 0,
            crash_thread_id: 0,
            shutdown: AtomicBool::new(false),
            exception_pointers: AtomicUsize::new(0),
            fault_thread_id: AtomicU32::new(0),
            data: std::cell::UnsafeCell::new(CrashData::default()),
            record_buffer: std::cell::UnsafeCell::new([0u8; RECORD_CAP]),
            log_guard: None,
        }
    }

    #[test]
    fn dump_result_formats_the_documented_wording() {
        let mut out = [0u8; 128];
        let len =
            dump::DumpResult::Written { bytes: 12_345 }.format("C:\\dumps\\client-1.dmp", &mut out);
        assert_eq!(
            std::str::from_utf8(&out[..len]).expect("utf8"),
            "written path=C:\\dumps\\client-1.dmp bytes=12345"
        );
        let len = dump::DumpResult::Disabled.format("", &mut out);
        assert_eq!(
            std::str::from_utf8(&out[..len]).expect("utf8"),
            "skipped_disabled"
        );
        let len = dump::DumpResult::SkippedNoSpace.format("", &mut out);
        assert_eq!(
            std::str::from_utf8(&out[..len]).expect("utf8"),
            "skipped_no_space"
        );
        let len = dump::DumpResult::Failed(112).format("", &mut out);
        assert_eq!(
            std::str::from_utf8(&out[..len]).expect("utf8"),
            "failed:112"
        );
    }

    #[test]
    fn dump_result_truncates_a_long_non_ascii_path_at_a_char_boundary() {
        let mut out = [0u8; 32];
        let path = format!("C:\\dumps\\{}", "\u{00e9}".repeat(64));
        let len = dump::DumpResult::Written { bytes: 1 }.format(&path, &mut out);
        assert!(len <= out.len());
        let text = std::str::from_utf8(&out[..len])
            .expect("truncated dump outcome must remain valid UTF-8");
        assert!(text.starts_with("written path=C:\\dumps\\"), "{text}");
    }

    #[test]
    fn dump_free_space_guard_respects_the_floor() {
        let dir = temp_dir("space");
        std::fs::create_dir_all(&dir).expect("create dir");
        let wide = ffi::wide_path(&dir);
        assert!(dump::has_free_space(&wide, 0));
        assert!(!dump::has_free_space(&wide, u64::MAX / 1024));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dump_is_skipped_below_the_free_space_floor() {
        let dir = temp_dir("floor");
        std::fs::create_dir_all(&dir).expect("create dir");
        let wide = ffi::wide_path(&dir);
        let fake = FakeDumpWriter::new(dump::DumpResult::Written { bytes: 1 });
        let request = dump::DumpRequest {
            dump_enabled: true,
            dump_handle: 0,
            process_id: 1,
            thread_id: 2,
            exception_pointers: ptr::null_mut(),
            directory_wide: &wide,
            free_space_floor_mb: u64::MAX / 1024,
        };
        // SAFETY: guard rejects before calling the fake, which ignores the handle and pointers.
        let result = unsafe { dump::run_dump(&fake, &request) };
        assert_eq!(result, dump::DumpResult::SkippedNoSpace);
        assert_eq!(
            fake.calls(),
            0,
            "fake dump writer must not run below the free-space floor"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fake_dump_writer_runs_above_the_free_space_floor() {
        let dir = temp_dir("floor-ok");
        std::fs::create_dir_all(&dir).expect("create dir");
        let wide = ffi::wide_path(&dir);
        let fake = FakeDumpWriter::new(dump::DumpResult::Written { bytes: 7 });
        let request = dump::DumpRequest {
            dump_enabled: true,
            dump_handle: 0,
            process_id: 1,
            thread_id: 2,
            exception_pointers: ptr::null_mut(),
            directory_wide: &wide,
            free_space_floor_mb: 0,
        };
        // SAFETY: guard rejects before calling the fake, which ignores the handle and pointers.
        let result = unsafe { dump::run_dump(&fake, &request) };
        assert_eq!(result, dump::DumpResult::Written { bytes: 7 });
        assert_eq!(fake.calls(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dump_switch_off_writes_only_the_record() {
        let dir = temp_dir("switch-off");
        std::fs::create_dir_all(&dir).expect("create dir");
        let config = HostConfig::from_lookup(|name| (name == DUMP_ENV).then(|| "0".to_owned()));
        let policy = config.crash_policy();
        assert!(!policy.dump_enabled);
        let state = test_state(&dir, policy);
        let data = CrashData {
            time_unix_ms: 1,
            exception: 0xC000_0005,
            address: 0x1_2345,
            thread: 7,
            ..CrashData::default()
        };
        let fake = FakeDumpWriter::new(dump::DumpResult::Written { bytes: 99 });
        let request = dump::DumpRequest {
            dump_enabled: state.policy.dump_enabled,
            dump_handle: state.dump_handle,
            process_id: state.pid,
            thread_id: 7,
            exception_pointers: ptr::null_mut(),
            directory_wide: &state.dump_dir_wide,
            free_space_floor_mb: state.policy.free_space_floor_mb,
        };
        // SAFETY: guard rejects before calling the fake, which ignores the handle and pointers.
        let result = unsafe { dump::run_dump(&fake, &request) };
        assert_eq!(result, dump::DumpResult::Disabled);
        finish_crash_outcome(&state, &data, result);
        let record = std::fs::read_to_string(dir.join("record.txt")).expect("read crash record");
        assert!(record.contains("dump=skipped_disabled"), "{record}");
        assert!(record.contains("exception=0xC0000005"), "{record}");
        assert_eq!(
            fake.calls(),
            0,
            "fake dump writer must not run with SIXM_DUMP=0"
        );
        let dumps = dmp_files(&dir);
        assert!(
            dumps.is_empty(),
            "SIXM_DUMP=0 must write only the record: {dumps:?}"
        );
        close_handle(state.record_handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only one test of the process can have the handler.
    static ARMED: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn arm_and_drop_leaves_no_dump_file() {
        let _alone = ARMED.lock().unwrap_or_else(|error| error.into_inner());
        let dir = temp_dir("armdrop");
        let arm = arm_crash_handling(CrashPolicy {
            dump_dir: dir.clone(),
            ..CrashPolicy::default()
        })
        .expect("arm crash handling");
        drop(arm);
        let dumps = dmp_files(&dir);
        assert!(dumps.is_empty(), "empty dump must be deleted: {dumps:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arm_with_dump_disabled_leaves_no_dmp_file() {
        let _alone = ARMED.lock().unwrap_or_else(|error| error.into_inner());
        let dir = temp_dir("armdisabled");
        let arm = arm_crash_handling(CrashPolicy {
            dump_dir: dir.clone(),
            dump_enabled: false,
            ..CrashPolicy::default()
        })
        .expect("arm crash handling with dump disabled");
        let dumps = dmp_files(&dir);
        assert!(
            dumps.is_empty(),
            "SIXM_DUMP=0 must not pre-create a .dmp: {dumps:?}"
        );
        drop(arm);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn child_crash_writes_record_and_dump() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            let root = PathBuf::from(dir);
            let guard = Arc::new(
                logging::init(
                    Role::Client,
                    &LogSettings {
                        dir: Some(root.join("logs")),
                        console: false,
                        file: true,
                        ..LogSettings::default()
                    },
                )
                .expect("child logging init"),
            );
            let arm = arm_crash_handling_with_log(
                CrashPolicy {
                    dump_dir: root,
                    wait_ms: SLOW_DUMP_MS,
                    ..CrashPolicy::default()
                },
                Some(Arc::clone(&guard)),
            )
            .expect("child arm crash handling");
            let _keep = (&guard, &arm);
            raise_access_violation();
        }
        run_crash_child("dump", ACCESS_VIOLATION, |dir| {
            let record_path = only_file_with_extension(dir, "txt");
            let text = std::fs::read_to_string(&record_path).expect("read crash record");
            assert!(text.contains("role=client"), "{text}");
            assert!(text.contains("loader_lock_window=0"), "{text}");
            assert!(text.contains("exception=0xC0000005"), "{text}");
            assert!(text.contains("module="), "{text}");
            assert!(text.contains("rva=0x"), "{text}");
            assert!(text.contains("dump=written path="), "{text}");
            assert!(text.contains(" bytes="), "{text}");
            let dump_path = only_file_with_extension(dir, "dmp");
            let metadata = std::fs::metadata(&dump_path).expect("dump metadata");
            assert!(metadata.len() > 0, "dump must be non-empty");
            assert!(
                text.contains(&format!("bytes={}", metadata.len())),
                "record size should match dump: {text}"
            );

            let log_path = only_file_with_extension(&dir.join("logs"), "log");
            let log = std::fs::read_to_string(&log_path).expect("read child log");
            let errors: Vec<_> = log
                .lines()
                .filter(|line| line.starts_with("ERROR "))
                .collect();
            assert_eq!(
                errors.len(),
                1,
                "expected exactly one error log line: {log}"
            );
            assert!(errors[0].contains("0xC0000005"), "{log}");
            assert!(
                errors[0].contains(dump_path.to_string_lossy().as_ref()),
                "error line must name the dump path: {log}"
            );
        });
    }

    #[test]
    fn child_loader_window_crash_skips_dump_and_leaves_no_dmp() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            let arm = arm_crash_handling(CrashPolicy {
                dump_dir: PathBuf::from(dir),
                ..CrashPolicy::default()
            })
            .expect("child arm crash handling");
            std::mem::forget(arm);
            loader_window::enter();
            raise_access_violation();
        }
        run_crash_child("loader_window", ACCESS_VIOLATION, |dir| {
            let record_path = only_file_with_extension(dir, "txt");
            let text = std::fs::read_to_string(&record_path).expect("read crash record");
            assert!(text.contains("loader_lock_window=1"), "{text}");
            assert!(text.contains("dump=skipped_loader_lock"), "{text}");
            assert!(text.contains("exception=0xC0000005"), "{text}");
            let dumps = dmp_files(dir);
            assert!(
                dumps.is_empty(),
                "loader-window crash must leave no .dmp: {dumps:?}"
            );
        });
    }

    #[test]
    fn child_dump_disabled_crash_logs_skipped_disabled() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            let root = PathBuf::from(dir);
            let guard = Arc::new(
                logging::init(
                    Role::Client,
                    &LogSettings {
                        dir: Some(root.join("logs")),
                        console: false,
                        file: true,
                        ..LogSettings::default()
                    },
                )
                .expect("child logging init"),
            );
            let arm = arm_crash_handling_with_log(
                CrashPolicy {
                    dump_dir: root,
                    dump_enabled: false,
                    ..CrashPolicy::default()
                },
                Some(Arc::clone(&guard)),
            )
            .expect("child arm crash handling");
            let _keep = (&guard, &arm);
            raise_access_violation();
        }
        run_crash_child("dump_disabled", ACCESS_VIOLATION, |dir| {
            let record_path = only_file_with_extension(dir, "txt");
            let text = std::fs::read_to_string(&record_path).expect("read crash record");
            assert!(text.contains("dump=skipped_disabled"), "{text}");
            assert!(text.contains("exception=0xC0000005"), "{text}");
            let dumps = dmp_files(dir);
            assert!(
                dumps.is_empty(),
                "SIXM_DUMP=0 must leave no .dmp: {dumps:?}"
            );
            let log_path = only_file_with_extension(&dir.join("logs"), "log");
            let log = std::fs::read_to_string(&log_path).expect("read child log");
            let errors: Vec<_> = log
                .lines()
                .filter(|line| line.starts_with("ERROR "))
                .collect();
            assert_eq!(
                errors.len(),
                1,
                "expected exactly one error log line: {log}"
            );
            assert!(errors[0].contains("0xC0000005"), "{log}");
            assert!(errors[0].contains("dump_path=skipped_disabled"), "{log}");
            assert!(
                !errors[0].contains(".dmp"),
                "disabled dump must not name a .dmp path: {log}"
            );
        });
    }

    #[test]
    fn child_second_thread_fault_waits_for_dump_then_terminates() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            let arm = arm_crash_handling(CrashPolicy {
                dump_dir: PathBuf::from(dir),
                wait_ms: SLOW_DUMP_MS,
                ..CrashPolicy::default()
            })
            .expect("child arm crash handling");
            let _keep = &arm;
            let ready = Arc::new(AtomicBool::new(false));
            let ready_second = Arc::clone(&ready);
            let _second = std::thread::Builder::new()
                .name("second-fault".to_owned())
                .spawn(move || {
                    ready_second.store(true, Ordering::Release);
                    while !super::CRASHED.load(Ordering::Acquire) {
                        std::hint::spin_loop();
                    }
                    raise_access_violation();
                })
                .expect("spawn second fault thread");
            while !ready.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            raise_access_violation();
        }
        run_crash_child("second_thread", ACCESS_VIOLATION, |dir| {
            let record_path = only_file_with_extension(dir, "txt");
            let text = std::fs::read_to_string(&record_path).expect("read crash record");
            assert!(text.contains("exception=0xC0000005"), "{text}");
            assert!(text.contains("dump=written path="), "{text}");
            let dump_path = only_file_with_extension(dir, "dmp");
            let metadata = std::fs::metadata(&dump_path).expect("dump metadata");
            assert!(metadata.len() > 0, "dump must be non-empty");
            assert!(
                text.contains(&format!("bytes={}", metadata.len())),
                "record size should match dump: {text}"
            );
        });
    }

    const ACCESS_VIOLATION: u32 = 0xC000_0005;
    const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

    /// `ud2; ret`
    const UD2: [u8; 3] = [0x0F, 0x0B, 0xC3];
    /// `xor eax, eax; mov al, [rax]; ret`
    const READ_NULL: [u8; 5] = [0x31, 0xC0, 0x8A, 0x00, 0xC3];
    static FOREIGN_PAGE: AtomicUsize = AtomicUsize::new(0);

    /// Code outside our module, which in a test is the test executable.
    fn foreign(code: &[u8]) -> extern "system" fn() {
        // SAFETY: a new readable, writable and executable page, never freed.
        let page = unsafe {
            VirtualAlloc(
                ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        };
        assert!(!page.is_null());
        FOREIGN_PAGE.store(page as usize, Ordering::Release);
        // SAFETY: the page holds more than `code` and ends every path of it with `ret`.
        unsafe {
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
            std::mem::transmute::<*mut c_void, extern "system" fn()>(page)
        }
    }

    /// What a layer does for its own faults: skip the two bytes that faulted and go on.
    unsafe extern "system" fn recover(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the dispatcher's live pointers.
        unsafe {
            let at = (*(*info).ExceptionRecord).ExceptionAddress as usize;
            let page = FOREIGN_PAGE.load(Ordering::Acquire);
            if at.wrapping_sub(page) >= 4096 {
                return vectored::EXCEPTION_CONTINUE_SEARCH;
            }
            (*(*info).ContextRecord).Rip += 2;
        }
        -1 // EXCEPTION_CONTINUE_EXECUTION
    }

    /// A child that dies of a fault must not leave Windows Error Reporting waiting for somebody.
    fn arm_child(dir: String) -> ArmGuard {
        // SAFETY: changes only how this test child reports its own death.
        unsafe { SetErrorMode(SEM_NOGPFAULTERRORBOX) };
        arm_crash_handling(CrashPolicy {
            dump_dir: PathBuf::from(dir),
            wait_ms: SLOW_DUMP_MS,
            ..CrashPolicy::default()
        })
        .expect("child arm crash handling")
    }

    /// The layer's handler comes after ours, at the end of the list, and still gets its fault.
    fn recovered_in_child(code: &[u8]) {
        let dir = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR").expect("child folder");
        let _arm = arm_child(dir.clone());
        // SAFETY: `recover` is a valid handler; position 0 puts it last.
        assert!(!unsafe { AddVectoredExceptionHandler(0, Some(recover)) }.is_null());
        foreign(code)();
        assert!(!super::CRASHED.load(Ordering::SeqCst));
        let record = only_file_with_extension(Path::new(&dir), "txt");
        assert_eq!(std::fs::metadata(record).expect("record").len(), 0);
        std::fs::write(Path::new(&dir).join("went-on"), b"").expect("marker");
    }

    #[test]
    fn child_recovered_foreign_instruction_goes_on() {
        if std::env::var_os("SIXM_SPIKE_CHILD_CRASH_DIR").is_some() {
            return recovered_in_child(&UD2);
        }
        run_crash_child("recovered_instruction", 0, |dir| {
            assert!(dir.join("went-on").exists(), "the child never got there");
        });
    }

    #[test]
    fn child_recovered_foreign_read_goes_on() {
        if std::env::var_os("SIXM_SPIKE_CHILD_CRASH_DIR").is_some() {
            return recovered_in_child(&READ_NULL);
        }
        run_crash_child("recovered_read", 0, |dir| {
            assert!(dir.join("went-on").exists(), "the child never got there");
        });
    }

    #[test]
    fn child_unhandled_foreign_fault_is_recorded_by_the_filter() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            let _arm = arm_child(dir);
            foreign(&UD2)();
            std::process::exit(1);
        }
        run_crash_child("unhandled", ILLEGAL_INSTRUCTION, |dir| {
            let text = std::fs::read_to_string(only_file_with_extension(dir, "txt"))
                .expect("read crash record");
            assert!(text.contains("exception=0xC000001D"), "{text}");
            assert!(text.contains("dump=written path="), "{text}");
            assert!(!text.contains("rva=0x"), "not our module: {text}");
            let dump = only_file_with_extension(dir, "dmp");
            assert!(std::fs::metadata(dump).expect("dump").len() > 0);
        });
    }

    /// Writes a mark and ends the process quietly (`EXCEPTION_EXECUTE_HANDLER`).
    unsafe extern "system" fn earlier_filter(_: *const EXCEPTION_POINTERS) -> i32 {
        let dir = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR").expect("child folder");
        std::fs::write(Path::new(&dir).join("earlier-filter"), b"").expect("marker");
        1
    }

    #[test]
    fn child_the_earlier_filter_is_called_after_the_record() {
        if let Ok(dir) = std::env::var("SIXM_SPIKE_CHILD_CRASH_DIR") {
            // SAFETY: a valid filter for the life of this child.
            unsafe { SetUnhandledExceptionFilter(Some(earlier_filter)) };
            let _arm = arm_child(dir);
            foreign(&READ_NULL)();
            std::process::exit(1);
        }
        run_crash_child("earlier_filter", ACCESS_VIOLATION, |dir| {
            assert!(
                dir.join("earlier-filter").exists(),
                "the filter was not called"
            );
            let text = std::fs::read_to_string(only_file_with_extension(dir, "txt"))
                .expect("read crash record");
            assert!(text.contains("exception=0xC0000005"), "{text}");
        });
    }

    #[test]
    fn disarming_puts_the_old_filter_back_only_when_ours_is_current() {
        let _alone = ARMED.lock().unwrap_or_else(|error| error.into_inner());
        let dir = temp_dir("filter");
        let policy = CrashPolicy {
            dump_dir: dir.clone(),
            dump_enabled: false,
            ..CrashPolicy::default()
        };
        let earlier = Some(earlier_filter as unsafe extern "system" fn(_) -> _);
        let address = |filter: LPTOP_LEVEL_EXCEPTION_FILTER| filter.map(|f| f as *const () as usize);
        // SAFETY: nothing in this process faults on purpose outside a child.
        unsafe {
            let original = SetUnhandledExceptionFilter(earlier);

            drop(arm_crash_handling(policy.clone()).expect("arm"));
            let restored = SetUnhandledExceptionFilter(earlier);
            assert_eq!(address(restored), address(earlier));

            let arm = arm_crash_handling(policy).expect("arm");
            SetUnhandledExceptionFilter(None);
            drop(arm);
            let left = SetUnhandledExceptionFilter(original);
            assert_eq!(address(left), None, "a filter set after ours stays");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn run_crash_child(mode: &str, exit_code: u32, verify: impl FnOnce(&Path)) {
        let dir = temp_dir(&format!("child-{mode}"));
        std::fs::create_dir_all(&dir).expect("create child dir");
        let exe = std::env::current_exe().expect("current test exe");
        let test_name = match mode {
            "dump" => "crash::tests::child_crash_writes_record_and_dump",
            "loader_window" => {
                "crash::tests::child_loader_window_crash_skips_dump_and_leaves_no_dmp"
            }
            "dump_disabled" => "crash::tests::child_dump_disabled_crash_logs_skipped_disabled",
            "second_thread" => {
                "crash::tests::child_second_thread_fault_waits_for_dump_then_terminates"
            }
            "recovered_instruction" => {
                "crash::tests::child_recovered_foreign_instruction_goes_on"
            }
            "recovered_read" => "crash::tests::child_recovered_foreign_read_goes_on",
            "unhandled" => "crash::tests::child_unhandled_foreign_fault_is_recorded_by_the_filter",
            "earlier_filter" => "crash::tests::child_the_earlier_filter_is_called_after_the_record",
            _ => panic!("unknown mode"),
        };
        let status = Command::new(exe)
            .arg("--exact")
            .arg(test_name)
            .arg("--nocapture")
            .env("SIXM_SPIKE_CHILD_CRASH_DIR", &dir)
            .env("SIXM_SPIKE_FAULT", "none")
            .status()
            .expect("spawn crash child");
        assert_eq!(
            status_code(status),
            Some(exit_code),
            "child must end as expected"
        );
        verify(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn status_code(status: ExitStatus) -> Option<u32> {
        status.code().map(|code| code as u32)
    }
}
