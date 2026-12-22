//! Client logic, independent of the game.
//!
//! # Owns
//! What a client does between the game API and the network: connection, prediction input and
//! entity display.
//!
//! # Must not
//! Use anything except `sixm-game-api`, `sixm-net`, `sixm-sync`, `sixm-proto`, `sixm-common` and
//! `sixm-telemetry` (`sixm-ui` and `sixm-scripting` once they exist).
//! Touch native code, a layer or a Windows API.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-game-api` for the game, `sixm-sync` for the state of the server, `sixm-proto` for its
//! `Welcome`, `sixm-common` for ids and ticks, `sixm-telemetry` for the time. Planned: `sixm-net`.
//!
//! # Entry points
//! [`Session`] (module `session`), one session from its `Welcome` on; [`RemoteEntities`] (module
//! `entity`), the entities of the others in this game; [`Environment`] (module `environment`), the
//! server's time of day and weather in it.
#![forbid(unsafe_code)]

pub mod entity;
pub mod environment;
pub mod session;

pub use entity::{FrameMoves, RemoteEntities};
pub use environment::Environment;
pub use session::Session;
