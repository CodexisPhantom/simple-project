//! The game-facing traits, in game terms: the only contract between
//! game-agnostic client logic and the game (game-adapter.md §11).
//!
//! # Owns
//! The traits `Game`, `World`, `Entity`, `Ped`, `Vehicle`, `Player`, `Camera`,
//! `Input`, `Tick` and `Frame` and the plain data they exchange: handles,
//! requests, statuses, input events, geometry and the 64-byte `PlayerState`.
//!
//! # Must not
//! Contain native ids, addresses, offsets or third-party types (layering rule
//! 2). Know an adapter. Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` only (00-context.md §5.2).
//!
//! # Entry points
//! `Game`, `World`, `Entity`, `Ped`, `Vehicle`, `Player`, `Camera`, `Input`,
//! `Tick`, `Frame`, their data types, and `Error` / `Result`.
#![forbid(unsafe_code)]

// The edge is part of the crate contract (00-context.md §5.2); nothing from
// sixm-common is consumed yet, so anchor it against Cargo's unused-dependency
// warning.
use sixm_common as _;

pub mod camera;
pub mod entity;
pub mod error;
pub mod frame;
pub mod game;
pub mod geometry;
pub mod input;
pub mod ped;
pub mod player;
pub mod tick;
pub mod vehicle;
pub mod world;

pub use camera::Camera;
pub use entity::{Entity, EntityHandle, EntityKind};
pub use error::{Error, Result};
pub use frame::Frame;
pub use game::Game;
pub use geometry::{Heading, Vec3};
pub use input::{Input, InputEvent, Key, MouseButton};
pub use ped::{AnimationState, MovementState, Ped, Seat};
pub use player::{Player, PlayerState};
pub use tick::{FrameId, Tick};
pub use vehicle::Vehicle;
pub use world::{ModelKey, PedRequest, SpawnId, SpawnStatus, VehicleRequest, World};
