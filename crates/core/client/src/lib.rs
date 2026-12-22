//! Client logic, independent of the game.
//!
//! # Owns
//! What a client does between the game API and the network: connection, prediction input and
//! entity display.
//!
//! # Must not
//! Use anything except `sixm-game-api`, `sixm-net`, `sixm-sync` and `sixm-proto` (`sixm-ui` and
//! `sixm-scripting` once they exist).
//! Touch native code, a layer or a Windows API.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-game-api` for the game. Planned: `sixm-sync`, `sixm-net`, `sixm-proto`, `sixm-common`.
//!
//! # Entry points
//! [`Environment`] (module `environment`), the server's time of day and weather in this game.
#![forbid(unsafe_code)]

pub mod environment;

pub use environment::Environment;
