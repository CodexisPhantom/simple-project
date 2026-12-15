//! SixM dedicated server: the process a server operator runs.
//!
//! # Owns
//! The server binary: argument and config parsing, wiring the server crates, running them.
//!
//! # Must not
//! Contain game-specific code (layering rule 5).
//! Hold logic worth a test; that lives in the core crates.
//!
//! # Depends on
//! Planned: `sixm-net`, `sixm-sync`, `sixm-world`, `sixm-proto`, `sixm-common` (apps -> core).
//! `sixm-common` for logging setup.
//!
//! # Entry points
//! `main`.

use sixm_common::logging::{self, LogSettings};
use sixm_common::paths::Role;

fn main() {
    let settings = LogSettings::default();
    let guard = logging::init(Role::Server, &settings).expect("initialise logging");
    let log_file = guard
        .log_file()
        .map_or_else(String::new, |path| path.display().to_string());
    tracing::info!(
        role = Role::Server.as_str(),
        pid = std::process::id(),
        log_file = %log_file,
        "sixm-server starting"
    );
    tracing::info!("sixm-server startup complete");
    // Hold the guard for the process lifetime; dropping it drains the ring and stops the
    // writer thread.
    drop(guard);
}
