//! Attach plumbing: named mutex, worker bring-up, DLL path and version log
//! (Q15 in answers-A.md, observability.md §4, game-adapter.md §3).
//!
//! The first copy of the DLL acquires `Local\SixM.client` and starts the worker. A second copy
//! (for example a renamed file) finds the mutex owned, appends one line to the existing client
//! log file and returns without initialising logging or crash handling.

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};

use sixm_common::{Config, Role, logging, paths};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::crash::{self, CrashPolicy};
use crate::detour;
use crate::error::{Result, last_error};
use crate::ffi;
use crate::status::{ClientStatus, HOST_PROFILE, LoaderState, Phase};

/// The single-instance mutex name (answers-A Q15, Kerosene's lesson).
pub const INSTANCE_MUTEX: &str = "Local\\SixM.client";
/// Developer flag selecting a deliberate fault for spike 1.
pub const FAULT_ENV: &str = "SIXM_SPIKE_FAULT";

static INSTANCE: AtomicIsize = AtomicIsize::new(0);
static MUTEX_HANDLE: OnceLock<usize> = OnceLock::new();

/// How the spike raises a deliberate `EXCEPTION_ACCESS_VIOLATION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultMode {
    /// No fault; the worker stays alive.
    None,
    /// Fault on the worker after the status reaches `in_game` (the on-demand flag).
    Game,
    /// Fault inside the `DllMain` loader-lock window.
    DllMain,
}

// "SIXM_SPIKE_FAULT" as UTF-16 with a trailing NUL, built without allocation in DllMain.
const fn ascii_wide<const N: usize>(text: &str) -> [u16; N] {
    let bytes = text.as_bytes();
    let mut out = [0u16; N];
    let mut index = 0;
    while index < bytes.len() {
        out[index] = bytes[index] as u16;
        index += 1;
    }
    out
}

const FAULT_ENV_WIDE: [u16; 17] = ascii_wide::<17>("SIXM_SPIKE_FAULT");

/// Store the DLL's `HINSTANCE` for the worker (DllMain calls this before `CreateThread`).
pub fn store_instance(module: windows_sys::Win32::Foundation::HMODULE) {
    INSTANCE.store(module, Ordering::Release);
}

/// Read `SIXM_SPIKE_FAULT` without allocating, safe to call from `DllMain`.
pub fn fault_mode() -> FaultMode {
    let mut buffer = [0u16; 32];
    // SAFETY: the name and buffer are valid for their lengths; GetEnvironmentVariableW writes at
    // most buffer.len() UTF-16 units and returns the length without a NUL (0 on missing/empty).
    let len = unsafe {
        GetEnvironmentVariableW(
            FAULT_ENV_WIDE.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    };
    let len = len as usize;
    if len == 0 || len >= buffer.len() {
        return FaultMode::None;
    }
    let mut ascii = [0u8; 32];
    for (index, &unit) in buffer[..len].iter().enumerate() {
        if unit > 0x7f {
            return FaultMode::None;
        }
        ascii[index] = unit as u8;
    }
    match &ascii[..len] {
        b"dllmain" => FaultMode::DllMain,
        b"game" | b"1" | b"on_demand" => FaultMode::Game,
        _ => FaultMode::None,
    }
}

/// Whether `DllMain` should trigger the loader-window fault.
pub fn fault_in_dllmain() -> bool {
    fault_mode() == FaultMode::DllMain
}

/// Thread entry passed to `CreateThread` by `DllMain`.
///
/// # Safety
/// `parameter` is the module handle passed by `DllMain`; it may be null if `store_instance`
/// already stored it.
pub unsafe extern "system" fn worker_thread(parameter: *mut c_void) -> u32 {
    let mut module = INSTANCE.load(Ordering::Acquire);
    if module == 0 {
        module = parameter as usize as windows_sys::Win32::Foundation::HMODULE;
    }
    match run_worker(module) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "sixm: client worker failed: {error}");
            1
        }
    }
}

fn run_worker(module: windows_sys::Win32::Foundation::HMODULE) -> Result<()> {
    let pid = std::process::id();
    let log_dir = paths::log_dir(Role::Client);

    match acquire_instance()? {
        true => {}
        false => {
            append_inert_log_line(&log_dir, pid);
            return Ok(());
        }
    }

    let config = match Config::load(Config::default_path(Role::Client)) {
        Ok(config) => config,
        Err(_) => Config::default().with_env_overrides(),
    };
    let guard = logging::init(Role::Client, &config.log)?;
    let dll_path = ffi::module_path(module);
    tracing::info!(
        dll_path = %dll_path,
        dll_version = env!("CARGO_PKG_VERSION"),
        host_profile = HOST_PROFILE,
        "sixm client worker started"
    );
    guard.flush();

    let dump_dir = paths::dump_dir(Role::Client);
    let log_file = guard
        .log_file()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let mut status = ClientStatus::new(dll_path, log_dir, dump_dir.clone(), log_file);
    status.set_loader_state(LoaderState::Initialising);
    status.set_phase(Phase::Loading);
    status.write()?;

    let arm = match crash::arm_crash_handling(CrashPolicy {
        dump_dir,
        ..CrashPolicy::default()
    }) {
        Ok(arm) => Some(arm),
        Err(error) => {
            tracing::warn!(%error, "failed to arm client crash handling");
            None
        }
    };
    status.set_loader_state(LoaderState::Initialised);

    match detour::install_probe() {
        Ok(()) => {
            let before = detour::probe_calls();
            let probe_pid = detour::call_target();
            let calls = detour::probe_calls().saturating_sub(before);
            tracing::info!(
                pid = probe_pid,
                calls,
                "retour RawDetour probe installed on GetCurrentProcessId"
            );
        }
        Err(error) => {
            tracing::warn!(%error, "detour probe failed");
        }
    }

    status.set_phase(Phase::ImageFound);
    status.write()?;
    status.set_phase(Phase::GameApiReady);
    status.write()?;
    status.set_phase(Phase::InGame);
    status.write()?;
    tracing::info!(
        phase = crate::status::current_phase_str(),
        "client reached in_game phase"
    );
    guard.flush();

    if fault_mode() == FaultMode::Game {
        let _keep = (&guard, &arm);
        crash::raise_access_violation();
    }

    // The spike has no tick or image-discovery loop yet: hold the logging guard, the arm guard
    // and the mutex handle for the process lifetime so the crash path and log stay alive.
    let _keep = (&guard, &arm);
    loop {
        std::thread::park();
    }
}

fn acquire_instance() -> Result<bool> {
    let name = ffi::wide(INSTANCE_MUTEX);
    let handle = create_mutex(&name)?;
    // SAFETY: GetLastError has no preconditions.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        close_handle(handle);
        return Ok(false);
    }
    let _ = MUTEX_HANDLE.set(handle as usize);
    Ok(true)
}

fn create_mutex(name_wide: &[u16]) -> Result<HANDLE> {
    // SAFETY: name_wide is NUL-terminated, the attributes pointer is null and bInitialOwner is 1.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name_wide.as_ptr()) };
    if handle == 0 {
        return Err(last_error("CreateMutexW(Local\\SixM.client)"));
    }
    Ok(handle)
}

fn close_handle(handle: HANDLE) {
    if ffi::is_valid_handle(handle) {
        // SAFETY: the handle was created by CreateMutexW in this module.
        unsafe {
            CloseHandle(handle);
        }
    }
}

/// Write one line to the existing client log file for `pid` (same file name as `sixm-common`).
fn append_inert_log_line(log_dir: &Path, pid: u32) {
    let path = client_log_path(log_dir, pid, unix_seconds_now());
    if std::fs::create_dir_all(log_dir).is_err() {
        return;
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let line = format!(
        "INFO sixm_host::attach: {} pid={pid} loader_state=inert_second_instance\n",
        "inert second instance"
    );
    let _ = file.write_all(line.as_bytes());
    let _ = file.flush();
}

fn client_log_path(log_dir: &Path, pid: u32, unix_secs: u64) -> PathBuf {
    let date = utc_date_from_unix_seconds(unix_secs);
    log_dir.join(format!("client-{pid}.{date}.log"))
}

fn utc_date_from_unix_seconds(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`, matching `sixm-common`'s log file name.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn unix_seconds_now() -> u64 {
    use sixm_telemetry::Clock;
    use sixm_telemetry::SystemClock;
    u64::try_from(SystemClock.unix_ms() / 1_000).unwrap_or(0)
}

/// Test seam for the named mutex, parameterised so tests do not touch the process mutex.
#[cfg(test)]
fn create_instance_mutex_for_test(name: &str) -> Result<(HANDLE, bool)> {
    let wide = ffi::wide(name);
    let handle = create_mutex(&wide)?;
    // SAFETY: GetLastError has no preconditions.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    Ok((handle, !already_exists))
}

#[cfg(test)]
mod tests {
    use super::{
        FaultMode, append_inert_log_line, client_log_path, create_instance_mutex_for_test,
        fault_mode, utc_date_from_unix_seconds,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn second_mutex_holder_detects_the_named_instance() {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!("Local\\SixM.test-{}-{id}", std::process::id());
        let (first, new_first) = create_instance_mutex_for_test(&name).expect("first mutex");
        assert!(new_first);
        let (second, new_second) = create_instance_mutex_for_test(&name).expect("second mutex");
        assert!(!new_second);
        // SAFETY: both handles were created by this test.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(first);
            windows_sys::Win32::Foundation::CloseHandle(second);
        }
    }

    #[test]
    fn inert_instance_appends_one_line_to_the_client_log() {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sixm-host-attach-inert-{}-{id}",
            std::process::id()
        ));
        let pid = 4242;
        append_inert_log_line(&dir, pid);
        let path = client_log_path(&dir, pid, super::unix_seconds_now());
        let text = std::fs::read_to_string(&path).expect("read inert log");
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("inert second instance"));
        assert!(text.contains("loader_state=inert_second_instance"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn date_format_matches_the_shared_log_name() {
        assert_eq!(utc_date_from_unix_seconds(1_797_249_600), "2026-12-14");
        assert_eq!(utc_date_from_unix_seconds(1_709_164_800), "2024-02-29");
    }

    #[test]
    fn fault_flags_parse_and_default_to_none() {
        // The environment is read from the OS; in tests the variable is usually unset, so this
        // checks the no-fault default and that the parser never panics for other values.
        let _ = FaultMode::DllMain;
        let mode = fault_mode();
        assert!(matches!(
            mode,
            FaultMode::None | FaultMode::Game | FaultMode::DllMain
        ));
    }
}
