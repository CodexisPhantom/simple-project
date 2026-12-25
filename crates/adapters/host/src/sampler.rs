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
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::error::{Result, last_error};

const MIB: usize = 1 << 20;

/// Starts the thread, which writes a line every `interval_ms` until the result is dropped.
pub(crate) fn start(guard: &Arc<LoggingGuard>, interval_ms: u64) -> Result<Sender<Infallible>> {
    let ram = guard.registry().gauge(names::CLIENT_RAM_PRIVATE_MB)?;
    let guard = Arc::clone(guard);
    let (stop, stopped) = mpsc::channel();
    let (mut samples, mut window) = (Vec::new(), Window::default());
    let step = move |due: sampler::Due| {
        if due.ram {
            match private_bytes() {
                Ok(bytes) => ram.set(i64::try_from(bytes / MIB).unwrap_or(i64::MAX)),
                Err(error) => tracing::debug!(%error, "memory of the process"),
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

/// What this process shares with no other: the measure of D15.
fn private_bytes() -> Result<usize> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the structure holds integers only, for which zero is a valid value.
    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    let out = (&raw mut counters)
        .cast::<c_void>()
        .cast::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: `out` points to `size` writable bytes that live through the call, and the function
    // tells the longer structure from the shorter one by that size. The handle of the own process
    // needs no closing.
    let is_read = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), out, size) };
    if is_read == 0 {
        return Err(last_error("K32GetProcessMemoryInfo"));
    }
    Ok(counters.PrivateUsage)
}

#[cfg(test)]
mod tests {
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
}
