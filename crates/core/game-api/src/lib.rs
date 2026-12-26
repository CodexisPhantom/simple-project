//! The game-facing traits, in game terms.
//!
//! # Owns
//! The traits `Game`, `World`, `Entity`, `Ped`, `Vehicle`, `Player`, `Camera`, `Input`, `Tick` and
//! `Frame`, the one `Error`/`Result` pair, and the plain data they exchange: `EntityHandle`,
//! `EntityKind`, `ModelKey`, `SpawnId`, `SpawnStatus`, `PedRequest`, `VehicleRequest`,
//! `MovementState`, `AnimationState`, `Seat`, `PlayerState`, `Key`, `MouseButton`, `InputEvent`,
//! `FrameId`, `Vec3` and `Heading`. This is the only game vocabulary a core crate may use.
//!
//! # Must not
//! Contain native ids, addresses, offsets or third-party types (layering rule 2).
//! Know an adapter.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-common`, and `sixm-telemetry` for the clock of the fake.
//!
//! # Entry points
//! The traits listed above, `Error` and `Result`; `FakeGame` (module `fake`, behind the `fake`
//! feature), which implements all of them without a game.
#![forbid(unsafe_code)]

pub mod camera;
pub mod entity;
pub mod error;
#[cfg(feature = "fake")]
pub mod fake;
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
    use std::mem::size_of;
    use std::time::Duration;

    use super::{
        AnimationState, Camera, Entity, EntityHandle, Error, Frame, FrameId, Game, Heading, Input,
        InputEvent, Key, ModelKey, MovementState, Ped, PedRequest, Player, PlayerState, Result,
        Seat, SpawnId, SpawnStatus, Tick, Vec3, Vehicle, VehicleRequest, World,
    };

    struct Stub;

    impl Game for Stub {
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

    impl World for Stub {
        fn entity(&self, _handle: EntityHandle) -> Option<super::EntityKind> {
            None
        }

        fn ped(&self, _handle: EntityHandle) -> Result<&dyn Ped> {
            Ok(self)
        }

        fn vehicle(&self, _handle: EntityHandle) -> Result<&dyn Vehicle> {
            Ok(self)
        }

        fn request_model(&self, _model: ModelKey) -> Result<()> {
            Ok(())
        }

        fn spawn_ped(&self, _request: PedRequest) -> Result<SpawnId> {
            Ok(SpawnId(0))
        }

        fn spawn_vehicle(&self, _request: VehicleRequest) -> Result<SpawnId> {
            Ok(SpawnId(0))
        }

        fn spawn_status(&self, _id: SpawnId) -> SpawnStatus {
            SpawnStatus::Pending
        }

        fn delete(&self, _handle: EntityHandle) -> Result<()> {
            Ok(())
        }

        fn suppress_single_player_state(&self) -> Result<()> {
            Err(Error::NotInBuild { native: "slot" })
        }

        fn set_time_of_day(&self, _minute_of_day: u16) -> Result<()> {
            Err(Error::NotInBuild { native: "slot" })
        }

        fn request_collision(&self, _at: Vec3) -> Result<()> {
            Ok(())
        }

        fn restore_single_player_state(&self) {}
        fn set_weather(&self, _weather_index: u16) -> Result<()> {
            Err(Error::NotInBuild { native: "slot" })
        }
    }

    impl Entity for Stub {
        fn handle(&self) -> EntityHandle {
            EntityHandle::default()
        }

        fn exists(&self) -> bool {
            false
        }

        fn position(&self) -> Result<Vec3> {
            Ok(Vec3::default())
        }

        fn heading(&self) -> Result<Heading> {
            Ok(Heading::default())
        }

        fn set_position(&self, _position: Vec3) -> Result<()> {
            Ok(())
        }

        fn set_heading(&self, _heading: Heading) -> Result<()> {
            Ok(())
        }

        fn set_frozen(&self, _frozen: bool) -> Result<()> {
            Ok(())
        }

        fn is_collision_loaded(&self) -> Result<bool> {
            Ok(true)
        }

        fn speed(&self) -> Result<f32> {
            Ok(0.0)
        }

        fn velocity(&self) -> Result<Vec3> {
            Ok(Vec3::default())
        }

        fn health(&self) -> Result<f32> {
            Err(Error::NotInBuild { native: "slot" })
        }

        fn set_health(&self, _health: f32) -> Result<()> {
            Err(Error::NotInBuild { native: "slot" })
        }

        fn is_dead(&self) -> Result<bool> {
            Ok(false)
        }
    }

    impl Ped for Stub {
        fn is_in_vehicle(&self) -> Result<bool> {
            Ok(false)
        }

        fn vehicle(&self) -> Result<Option<EntityHandle>> {
            Ok(None)
        }

        fn seat(&self) -> Result<Option<Seat>> {
            Ok(None)
        }

        fn movement(&self) -> Result<MovementState> {
            Ok(MovementState(0.0))
        }

        fn animation(&self) -> Result<AnimationState> {
            Ok(AnimationState::default())
        }

        fn put_in_vehicle(&self, _vehicle: EntityHandle, _seat: Seat) -> Result<()> {
            Ok(())
        }
    }

    impl Vehicle for Stub {
        fn driver(&self) -> Result<Option<EntityHandle>> {
            Ok(None)
        }

        fn occupant(&self, _seat: Seat) -> Result<Option<EntityHandle>> {
            Ok(None)
        }

        fn seat_count(&self) -> Result<u8> {
            Ok(0)
        }
    }

    impl Player for Stub {
        fn ped(&self) -> Result<EntityHandle> {
            Ok(EntityHandle::default())
        }

        fn state(&self) -> Result<PlayerState> {
            Ok(PlayerState::default())
        }

        fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
            Ok(None)
        }
    }

    impl Camera for Stub {
        fn position(&self) -> Result<Vec3> {
            Ok(Vec3::default())
        }

        fn forward(&self) -> Result<Vec3> {
            Ok(Vec3::default())
        }
    }

    impl Input for Stub {
        fn capture(&self) -> Result<()> {
            Ok(())
        }

        fn release(&self) -> Result<()> {
            Ok(())
        }

        fn captured(&self) -> bool {
            false
        }

        fn is_down(&self, _key: Key) -> bool {
            false
        }

        fn drain(&self, _out: &mut Vec<InputEvent>) -> usize {
            0
        }
    }

    impl Tick for Stub {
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

    impl Frame for Stub {
        fn presented(&self) -> u64 {
            0
        }

        fn budget_left(&self) -> Duration {
            Duration::ZERO
        }
    }

    #[test]
    fn every_trait_is_object_safe() {
        let stub = Stub;
        let _: &dyn Game = &stub;
        let _: &dyn World = &stub;
        let _: &dyn Entity = &stub;
        let _: &dyn Ped = &stub;
        let _: &dyn Vehicle = &stub;
        let _: &dyn Player = &stub;
        let _: &dyn Camera = &stub;
        let _: &dyn Input = &stub;
        let _: &dyn Tick = &stub;
        let _: &dyn Frame = &stub;
    }

    #[test]
    fn fixed_sizes_are_pinned() {
        assert_eq!(size_of::<EntityHandle>(), 16);
        assert_eq!(size_of::<PlayerState>(), 64);
        assert_eq!(size_of::<FrameId>(), 8);
        assert_eq!(size_of::<ModelKey>(), 8);
    }
}
