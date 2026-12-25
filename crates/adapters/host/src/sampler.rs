//! The metrics line of the client log, and the memory of the process in it (observability.md §5.2
//! and §5.4). Both have a thread of their own: reading the memory is a system call, and the frames
//! of the game must not wait for it.

use std::convert::Infallible;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use sixm_common::logging::LoggingGuard;
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::{Window, export, names, sampler};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::error::{Result, last_error};

const MIB: usize = 1 << 20;

/// Starts the thread, which writes a line every `interval_ms` until the result is dropped.
pub(crate) fn start(guard: &Arc<LoggingGuard>, interval_ms: u64) -> Result<Sender<Infallible>> {
    let ram = guard.registry().gauge(names::CLIENT_RAM_PRIVATE_MB)?;
    let ui_working_set = guard
        .registry()
        .gauge(names::CLIENT_UI_RAM_WORKING_SET_MB)?;
    let ui_private = guard.registry().gauge(names::CLIENT_UI_RAM_PRIVATE_MB)?;
    let guard = Arc::clone(guard);
    let (stop, stopped) = mpsc::channel();
    let (mut samples, mut window) = (Vec::new(), Window::default());
    let step = move |due: sampler::Due| {
        if due.ram {
            match private_bytes() {
                Ok(bytes) => ram.set(mib(bytes)),
                Err(error) => tracing::debug!(%error, "memory of the process"),
            }
            match browser_memory() {
                Ok(memory) => {
                    ui_working_set.set(mib(memory.working_set));
                    ui_private.set(mib(memory.private));
                }
                Err(error) => tracing::debug!(%error, "memory of the browser"),
            }
        }
        if due.line {
            guard.metrics_snapshot(&mut samples);
            window.roll(&mut samples);
            tracing::info!("{}", export::log_line(&samples));
            #[cfg(feature = "dev-tools")]
            crate::present::dev_tools::client_metrics(export::table(&samples));
        }
        Ok::<_, Infallible>(())
    };
    thread::Builder::new()
        .name("sixm-metrics".to_owned())
        .spawn(move || {
            sampler::run(
                Duration::from_millis(interval_ms),
                &SystemClock,
                &stopped,
                step,
            )
        })?;
    Ok(stop)
}

fn mib(bytes: usize) -> i64 {
    i64::try_from(bytes / MIB).unwrap_or(i64::MAX)
}

/// What this process shares with no other: the measure of D15.
fn private_bytes() -> Result<usize> {
    // SAFETY: the handle of the own process needs no closing.
    let own = unsafe { GetCurrentProcess() };
    Ok(counters(own)?.PrivateUsage)
}

fn counters(process: HANDLE) -> Result<PROCESS_MEMORY_COUNTERS_EX> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the structure holds integers only, for which zero is a valid value.
    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    let out = (&raw mut counters)
        .cast::<c_void>()
        .cast::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: `out` points to `size` writable bytes that live through the call, and the function
    // tells the longer structure from the shorter one by that size. `process` is a handle that
    // the call only reads through.
    let is_read = unsafe { K32GetProcessMemoryInfo(process, out, size) };
    if is_read == 0 {
        return Err(last_error("K32GetProcessMemoryInfo"));
    }
    Ok(counters)
}

/// The file of every process of the browser (sixm-ui-cef).
const BROWSER: &str = "sixm-ui-helper.exe";

/// One process of the system.
struct Process {
    id: u32,
    parent: u32,
    /// The name of its file.
    name: String,
}

/// The processes of our browser: the helper that `game` started, and all that it started, which are
/// its renderers, its GPU and its utility processes. Another game on the machine has its own.
fn browser_of(all: &[Process], game: u32) -> Vec<u32> {
    let is_helper = |it: &&Process| it.parent == game && it.name.eq_ignore_ascii_case(BROWSER);
    let mut found: Vec<u32> = all.iter().filter(is_helper).map(|it| it.id).collect();
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for child in all.iter().filter(|it| it.parent == parent) {
            // Numbers of processes are used again, so a parent's can lead in a circle.
            if child.id != game && !found.contains(&child.id) {
                found.push(child.id);
            }
        }
    }
    found
}

/// What processes take of the memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Memory {
    working_set: usize,
    private: usize,
}

/// The processes together. One that has ended since the list was made takes nothing.
fn sum(ids: &[u32], of: impl Fn(u32) -> Option<Memory>) -> Memory {
    ids.iter()
        .filter_map(|&id| of(id))
        .fold(Memory::default(), |sum, it| Memory {
            working_set: sum.working_set + it.working_set,
            private: sum.private + it.private,
        })
}

/// The measure of B4.
fn browser_memory() -> Result<Memory> {
    let all = processes()?;
    // SAFETY: a query of the own process.
    let game = unsafe { GetCurrentProcessId() };
    Ok(sum(&browser_of(&all, game), memory_of))
}

fn processes() -> Result<Vec<Process>> {
    // SAFETY: a snapshot of the processes takes no pointer.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateToolhelp32Snapshot"));
    }
    // SAFETY: the structure holds integers only, for which zero is a valid value.
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut all = Vec::new();
    // SAFETY: `snapshot` is open, and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while more != 0 {
        let name = &entry.szExeFile;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        all.push(Process {
            id: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&name[..end]),
        });
        // SAFETY: as for the first one.
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    // SAFETY: `snapshot` is open and is not used again.
    unsafe { CloseHandle(snapshot) };
    Ok(all)
}

fn memory_of(id: u32) -> Option<Memory> {
    // SAFETY: asks for a handle by number; 0 says there is none.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process == 0 {
        return None;
    }
    let counters = counters(process);
    // SAFETY: the handle is ours and is not used again.
    unsafe { CloseHandle(process) };
    counters.ok().map(|it| Memory {
        working_set: it.WorkingSetSize,
        private: it.PrivateUsage,
    })
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::Clock;

    use super::*;

    #[test]
    fn the_private_memory_grows_with_what_is_allocated() {
        let before = private_bytes().expect("readable");
        assert!(before > 0);
        let block = std::hint::black_box(vec![1_u8; 64 * MIB]);
        let after = private_bytes().expect("readable");
        // Other tests of the process may free something meanwhile.
        assert!(after > before + 32 * MIB, "{before} then {after}");
        drop(block);
    }

    #[test]
    fn the_browser_is_the_helper_and_all_it_started() {
        let process = |id, parent, name: &str| Process {
            id,
            parent,
            name: name.to_owned(),
        };
        let all = [
            process(10, 1, "gta6.exe"),
            // The browser, a renderer, the GPU and a utility process.
            process(20, 10, "sixm-ui-helper.exe"),
            process(21, 20, "SIXM-UI-HELPER.EXE"),
            process(22, 20, "sixm-ui-helper.exe"),
            process(23, 22, "sixm-ui-helper.exe"),
            // Another child of the game, and the helper of another game.
            process(30, 10, "crashpad.exe"),
            process(40, 2, "sixm-ui-helper.exe"),
            process(41, 40, "sixm-ui-helper.exe"),
            // A used number that leads in a circle.
            process(10, 23, "gta6.exe"),
        ];
        assert_eq!(browser_of(&all, 10), [20, 21, 22, 23]);
        assert_eq!(browser_of(&all, 99), [0_u32; 0]);

        // The four kinds, one of which has ended since the list was made.
        let each = |id| {
            let working_set = usize::try_from(id).expect("small");
            (id != 23).then_some(Memory {
                working_set,
                private: working_set * 2,
            })
        };
        let expected = Memory {
            working_set: 20 + 21 + 22,
            private: (20 + 21 + 22) * 2,
        };
        assert_eq!(sum(&browser_of(&all, 10), each), expected);
    }

    #[test]
    fn a_walk_over_the_processes_takes_less_than_a_sample_period() {
        let clock = SystemClock;
        let began = clock.monotonic_ns();
        let all = processes().expect("a list");
        browser_memory().expect("readable");
        assert!(clock.monotonic_ns() - began < 5_000_000_000);
        // SAFETY: a query of the own process.
        let own = unsafe { GetCurrentProcessId() };
        assert!(all.iter().any(|it| it.id == own));
        assert!(memory_of(own).is_some_and(|it| it.working_set > 0 && it.private > 0));
    }
}
