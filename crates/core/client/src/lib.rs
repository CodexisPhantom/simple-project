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
//! Planned: `sixm-game-api`, `sixm-sync`, `sixm-net`, `sixm-proto`, `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
