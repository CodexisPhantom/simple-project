//! SixM bot: a headless client driven by a fake game.
//!
//! # Owns
//! A client process with no game, used by the MVP exit test, the load tests and the headless
//! resource tests (D1, D18).
//!
//! # Must not
//! Contain game-specific code beyond the fake game.
//! Hold logic worth a test; that lives in the core crates.
//!
//! # Depends on
//! `sixm-telemetry`; planned: `sixm-client-core`, `sixm-game-api`, `sixm-sync`, `sixm-net`,
//! `sixm-proto`, `sixm-common`.
//!
//! # Entry points
//! `main`.

use sixm_telemetry::Role;

fn main() {
    sixm_telemetry::crash::panic_hook::install(Role::Bot);
}
