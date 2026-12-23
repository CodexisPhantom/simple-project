//! The tests of a resource, without the game (scripting.md §7.7).
//!
//! # Owns
//! `sixm test`: which files of a resource are tests, a server and a client for them to run in, and
//! the report. The server is the real host of scripts at 30 ticks per second with one player on it.
//! The client is the one of the game and of `sixm-bot`, over the fake game, and nothing draws its
//! pages. Every file gets a new one.
//!
//! # Must not
//! Load CEF, open a socket or need the game.
//! Define what a test may call: that is `sixm_scripting::test`.
//!
//! # Depends on
//! `sixm-scripting` for the host and the functions of a test, `sixm-client-core` for the client,
//! `sixm-game-api` for the fake game, `sixm-ui` for a backend that only takes notes,
//! `sixm-resources` for packages and what they keep, `sixm-security` for capabilities, `sixm-proto`
//! for the messages, `sixm-common` for ids, `sixm-telemetry` for the clock.
//!
//! # Entry points
//! [`run`].
#![forbid(unsafe_code)]

mod client;
mod clock;
mod files;
mod report;
mod run;
mod server;

use std::io;
use std::path::PathBuf;

pub use run::run;

/// How the tests of a resource went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tests that ran. A file that could not be read is one.
    pub tests: u32,
    /// Those that failed.
    pub failed: u32,
    /// How many times one of them compared something.
    pub checks: u32,
}

/// Why no test ran.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The package, or one it depends on, cannot be used.
    #[error(transparent)]
    Package(#[from] sixm_resources::Error),
    /// Something it depends on is not beside it.
    #[error("{0}. `sixm test` looks for it beside the resource")]
    Order(#[from] sixm_resources::order::OrderError),
    /// It has none.
    #[error("no tests: {} has no file named server…_spec.lua or client…_spec.lua", .0.display())]
    NoSpecs(PathBuf),
    /// Nobody can say where a file is to run.
    #[error("{}: the name has to start with server or client, which says where it runs", .0.display())]
    NoSide(PathBuf),
    /// A file could not be read.
    #[error("{}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the system said.
        source: io::Error,
    },
    /// The report could not be written.
    #[error("the report: {0}")]
    Report(io::Error),
}
