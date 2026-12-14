//! Metrics registry, crash record, position log, log paths and the clock abstraction.
//!
//! # Owns
//! The metrics registry, the crash record, the position log, the log paths and the
//! clock abstraction (ADR-0025). This skeleton (M0-007) provides `Role`, the path
//! tree and `Clock`; the registry, crash record and position log land in later
//! M0 issues. Nothing here sends anything anywhere (observability.md §2.6).
//!
//! # Must not
//! Know the game, a layer or an adapter.
//! Use `unsafe`, any Windows API, or perform I/O at construction time: the path
//! functions are pure functions of the role and the environment.
//!
//! # Depends on
//! Nothing. This crate sits at the bottom of `crates/core/`; `sixm-common`
//! depends on it (ADR-0025).
//!
//! # Entry points
//! `Clock`, `SystemClock`, `VirtualClock`, `MonotonicUs` (module `clock`),
//! `data_dir(role)`, `log_dir(role)`, `dump_dir(role)`,
//! `crash_record_path(role, pid, start_unix)`, `status_dir()`,
//! `session_dir(session_id)` and `Role`
//! (module `paths`), `crash::record`, `crash::panic_hook::install`,
//! `crash::write_now` (module `crash`),
//! and `Error` / `Result` (module `error`).
#![forbid(unsafe_code)]

pub mod clock;
pub mod crash;
pub mod error;
pub mod paths;

pub use clock::{Clock, MonotonicUs, SystemClock, VirtualClock};
pub use error::{Error, Result};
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
