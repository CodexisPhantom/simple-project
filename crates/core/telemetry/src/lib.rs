//! Metrics registry, crash record, position log, log paths and the clock abstraction.
//!
//! # Owns
//! The metrics registry, the crash record, the position log, the log paths, the
//! clock abstraction (ADR-0025), and the rule and report of the step-up load test (`loadtest`). M0-007 provides `Role`, the path tree and `Clock`;
//! M0-008 adds the metrics registry, histograms, snapshots and the log-line,
//! table and JSON renderers (`metrics`), and M3-011 the operator's console (`console`). The crash record and panic hook are also
//! provided here; the position log format, writer, reader and `compare` live in
//! `position_log`. Nothing here sends anything anywhere (observability.md §2.6).
//!
//! # Must not
//! Know the game, a layer or an adapter.
//! Use `unsafe`, any Windows API, or perform I/O at construction time: the path
//! functions are pure functions of the role and the environment.
//!
//! # Depends on
//! Only `sixm-thread-time`, which has the one system call for the clock that `std` lacks.
//! `sixm-common` depends on this crate (ADR-0025).
//!
//! # Entry points
//! `Clock`, `SystemClock`, `VirtualClock`, `MonotonicUs` (module `clock`),
//! `data_dir(role)`, `log_dir(role)`, `dump_dir(role)`, `dump_file_name(...)`,
//! `crash_record_path(...)`, `status_dir()`, `launch_dir()`, `session_dir(session_id)` and
//! `Role` (module `paths`), `Counter`, `Gauge`, `Histogram`, `Registry`, `Sample`,
//! `MetricsReader`, `MetricKind`, `MetricSpec`, `METRIC_TABLE` and `names` (module `metrics`,
//! renderers in `metrics::export`), `Console` and `console::metrics`, `CrashRecord` and
//! `crash::panic_hook::install(role)` (module `crash`), [`position_log::PositionLogWriter`]
//! and [`position_log::read_position_log`] (module `position_log`), and
//! `Error` / `Result` (module `error`).
#![forbid(unsafe_code)]

pub mod clock;
pub mod console;
pub mod crash;
pub mod error;
pub mod loadtest;
pub mod metrics;
pub mod paths;
pub mod position_log;

pub use clock::{Clock, MonotonicUs, SystemClock, VirtualClock};
pub use console::Console;
pub use crash::CrashRecord;
pub use error::{Error, Result};
pub use metrics::{Counter, Gauge, Histogram, Registry, Sample};
pub use paths::Role;

#[cfg(test)]
mod tests {
    use super::{Clock, SystemClock, VirtualClock};

    // P6 row 1: this crate builds on Linux and uses no Windows API. Compile-time
    // assertion (never called): both clock implementations satisfy the portable
    // `Clock` contract over `std` only. The crate also has no dependency that
    // could pull in a Windows API: `Cargo.toml` declares none.
    const _: fn() = || {
        fn assert_clock<T: Clock + Send + Sync>() {}
        assert_clock::<SystemClock>();
        assert_clock::<VirtualClock>();
        let _clock = VirtualClock::new(0, 0);
    };
}
