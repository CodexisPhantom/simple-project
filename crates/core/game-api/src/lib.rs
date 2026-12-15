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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        AnimationState, Camera, Entity, EntityHandle, Error, Frame, Game, Heading, Input,
        InputEvent, ModelKey, Ped, PedRequest, Player, PlayerState, Result, Seat, SpawnId,
        SpawnStatus, Tick, Vec3, Vehicle, VehicleRequest, World,
    };

    #[test]
    fn player_state_is_64_bytes() {
        assert_eq!(core::mem::size_of::<PlayerState>(), 64);
        assert_eq!(core::mem::offset_of!(PlayerState, position), 0);
        assert_eq!(core::mem::offset_of!(PlayerState, heading), 12);
        assert_eq!(core::mem::offset_of!(PlayerState, velocity), 16);
        assert_eq!(core::mem::offset_of!(PlayerState, movement), 28);
        assert_eq!(core::mem::offset_of!(PlayerState, animation), 32);
        assert_eq!(core::mem::offset_of!(PlayerState, vehicle), 40);
        assert_eq!(core::mem::offset_of!(PlayerState, seat), 56);
        assert_eq!(core::mem::offset_of!(PlayerState, flags), 57);
        assert_eq!(core::mem::size_of::<AnimationState>(), 8);
    }

    #[test]
    fn entity_handle_is_16_bytes() {
        assert_eq!(core::mem::size_of::<EntityHandle>(), 16);
        assert_eq!(EntityHandle::default(), EntityHandle::NONE);
        assert!(EntityHandle::NONE.is_none());
    }

    struct Dummy;

    impl Entity for Dummy {
        fn handle(&self) -> EntityHandle {
            EntityHandle::NONE
        }

        fn exists(&self) -> bool {
            false
        }

        fn position(&self) -> Result<Vec3> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn heading(&self) -> Result<Heading> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn set_position(&self, _position: Vec3) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn set_heading(&self, _heading: Heading) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn speed(&self) -> Result<f32> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn is_dead(&self) -> Result<bool> {
            Err(Error::NotInBuild { native: "test" })
        }
    }

    impl Ped for Dummy {
        fn is_in_vehicle(&self) -> Result<bool> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn vehicle(&self) -> Result<Option<EntityHandle>> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn seat(&self) -> Result<Option<Seat>> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn movement(&self) -> Result<crate::MovementState> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn animation(&self) -> Result<AnimationState> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn put_in_vehicle(&self, _vehicle: EntityHandle, _seat: Seat) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }
    }

    impl Vehicle for Dummy {
        fn driver(&self) -> Result<Option<EntityHandle>> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn occupant(&self, _seat: Seat) -> Result<Option<EntityHandle>> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn seat_count(&self) -> Result<u8> {
            Err(Error::NotInBuild { native: "test" })
        }
    }

    impl World for Dummy {
        fn entity(&self, _handle: EntityHandle) -> Option<crate::EntityKind> {
            None
        }

        fn ped(&self, _handle: EntityHandle) -> Result<&dyn Ped> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn vehicle(&self, _handle: EntityHandle) -> Result<&dyn Vehicle> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn request_model(&self, _model: ModelKey) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn spawn_ped(&self, _request: PedRequest) -> Result<SpawnId> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn spawn_vehicle(&self, _request: VehicleRequest) -> Result<SpawnId> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn spawn_status(&self, _id: SpawnId) -> SpawnStatus {
            SpawnStatus::Unknown
        }

        fn delete(&self, _handle: EntityHandle) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn suppress_single_player_state(&self) -> Result<()> {
            Err(Error::NotInBuild {
                native: "suppression",
            })
        }

        fn set_time_of_day(&self, _minute_of_day: u16) -> Result<()> {
            Err(Error::NotInBuild {
                native: "set_time_of_day",
            })
        }

        fn set_weather(&self, _weather_index: u16) -> Result<()> {
            Err(Error::NotInBuild {
                native: "set_weather",
            })
        }
    }

    impl Player for Dummy {
        fn ped(&self) -> Result<EntityHandle> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn state(&self) -> Result<PlayerState> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
            Err(Error::NotInBuild { native: "test" })
        }
    }

    impl Camera for Dummy {
        fn position(&self) -> Result<Vec3> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn forward(&self) -> Result<Vec3> {
            Err(Error::NotInBuild { native: "test" })
        }
    }

    impl Input for Dummy {
        fn capture(&self) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn release(&self) -> Result<()> {
            Err(Error::NotInBuild { native: "test" })
        }

        fn captured(&self) -> bool {
            false
        }

        fn drain(&self, _out: &mut Vec<InputEvent>) -> usize {
            0
        }
    }

    impl Tick for Dummy {
        fn frame(&self) -> u64 {
            0
        }

        fn thread(&self) -> i64 {
            0
        }

        fn elected(&self) -> bool {
            false
        }
    }

    impl Frame for Dummy {
        fn presented(&self) -> u64 {
            0
        }

        fn budget_left(&self) -> Duration {
            Duration::ZERO
        }
    }

    impl Game for Dummy {
        fn world(&self) -> &dyn World {
            self
        }

        fn player(&self) -> Result<&dyn Player> {
            Ok(self)
        }

        fn input(&self) -> &dyn Input {
            self
        }

        fn camera(&self) -> &dyn Camera {
            self
        }

        fn tick(&self) -> &dyn Tick {
            self
        }

        fn frame(&self) -> &dyn Frame {
            self
        }
    }

    #[test]
    fn every_trait_is_object_safe() {
        let dummy = Dummy;
        let _: &dyn Game = &dummy;
        let _: &dyn World = &dummy;
        let _: &dyn Entity = &dummy;
        let _: &dyn Ped = &dummy;
        let _: &dyn Vehicle = &dummy;
        let _: &dyn Player = &dummy;
        let _: &dyn Camera = &dummy;
        let _: &dyn Input = &dummy;
        let _: &dyn Tick = &dummy;
        let _: &dyn Frame = &dummy;
    }
}
