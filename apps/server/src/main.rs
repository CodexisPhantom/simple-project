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
//! `sixm-telemetry` (crash panic hook). None else yet.
//!
//! # Entry points
//! `main`.

fn main() {
    sixm_telemetry::crash::panic_hook::install(sixm_telemetry::Role::Server);
}
