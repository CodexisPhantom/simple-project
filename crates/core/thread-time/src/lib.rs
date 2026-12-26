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

/// Not asked yet: what Windows tells is measured first (#552).
#[cfg(not(unix))]
pub fn cpu_us() -> Option<i64> {
    None
}
