//! The processor time of the calling thread, which `std` does not tell.
//!
//! # Owns
//! The one system call for it, so that `sixm-telemetry` and what reads its clock stay without
//! `unsafe`.
//!
//! # Must not
//! Do anything else.
//!
//! # Depends on
//! No crate of the workspace.
//!
//! # Entry points
//! [`cpu_us`].

/// Microseconds of processor time the calling thread has used, in steps of a microsecond or less.
/// `None` where that cannot be told.
#[cfg(unix)]
pub fn cpu_us() -> Option<i64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is writable, and the clock is the one of the calling thread.
    let made = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    (made == 0).then(|| time.tv_sec * 1_000_000 + time.tv_nsec / 1_000)
}

/// Windows counts the cycles of a thread at the rate of the time stamp counter; its times of a thread
/// (`GetThreadTimes`) have steps of 15.6 ms (#552).
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn cpu_us() -> Option<i64> {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Threading::GetCurrentThread;
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

    static CYCLES_PER_US: OnceLock<f64> = OnceLock::new();
    let per_us = *CYCLES_PER_US.get_or_init(cycles_per_us);
    let mut cycles = 0;
    // SAFETY: the calling thread, and a number to write to.
    let told = unsafe { QueryThreadCycleTime(GetCurrentThread(), &raw mut cycles) };
    (told != 0 && per_us > 0.0).then(|| (cycles as f64 / per_us) as i64)
}

/// The middle one of three short measurements, so that a pause in one of them does not count.
#[cfg(all(windows, target_arch = "x86_64"))]
fn cycles_per_us() -> f64 {
    use std::arch::x86_64::_rdtsc;
    use std::time::{Duration, Instant};

    let mut rates = [0.0; 3];
    for rate in &mut rates {
        // SAFETY: every x86_64 processor has the counter.
        let (start, before) = (Instant::now(), unsafe { _rdtsc() });
        while start.elapsed() < Duration::from_micros(100) {
            std::hint::spin_loop();
        }
        // SAFETY: as above.
        let (passed, after) = (start.elapsed(), unsafe { _rdtsc() });
        *rate = after.wrapping_sub(before) as f64 / (passed.as_secs_f64() * 1e6);
    }
    rates.sort_by(f64::total_cmp);
    rates[1]
}

#[cfg(not(any(unix, all(windows, target_arch = "x86_64"))))]
pub fn cpu_us() -> Option<i64> {
    None
}
