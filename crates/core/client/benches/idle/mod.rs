//! A game whose world does nothing: every entity is there, and takes what it is told.

use sixm_game_api::fake::FakeGame;
use sixm_game_api::{
    AnimationState, Camera, Entity, EntityHandle, EntityKind, Frame, Game, Heading, Input,
    ModelKey, MovementState, Ped, PedRequest, Player, Result, Seat, SpawnId, SpawnStatus, Tick,
    Vec3, Vehicle, VehicleRequest, World,
};

/// The fake game, with [`Nothing`] for its world. The player is still the one of the fake.
pub struct Idle<'a>(pub &'a FakeGame);

impl Game for Idle<'_> {
    fn world(&self) -> &dyn World {
        &Nothing
    }

    fn player(&self) -> Result<&dyn Player> {
        self.0.player()
    }

    fn input(&self) -> &dyn Input {
        self.0.input()
    }

    fn camera(&self) -> &dyn Camera {
        self.0.camera()
    }

    fn tick(&self) -> &dyn Tick {
        self.0.tick()
    }

    fn frame(&self) -> &dyn Frame {
        Game::frame(self.0)
    }
}

struct Nothing;

impl World for Nothing {
    fn entity(&self, _: EntityHandle) -> Option<EntityKind> {
        None
    }

    fn ped(&self, _: EntityHandle) -> Result<&dyn Ped> {
        Ok(self)
    }

    fn vehicle(&self, _: EntityHandle) -> Result<&dyn Vehicle> {
        Ok(self)
    }

    fn request_model(&self, _: ModelKey) -> Result<()> {
        Ok(())
    }

    fn spawn_ped(&self, _: PedRequest) -> Result<SpawnId> {
        Ok(SpawnId(0))
    }

    fn spawn_vehicle(&self, _: VehicleRequest) -> Result<SpawnId> {
        Ok(SpawnId(0))
    }

    fn spawn_status(&self, _: SpawnId) -> SpawnStatus {
        SpawnStatus::Pending
    }

    fn delete(&self, _: EntityHandle) -> Result<()> {
        Ok(())
    }

    fn request_collision(&self, _: Vec3) -> Result<()> {
        Ok(())
    }

    fn restore_single_player_state(&self) {}

    fn suppress_single_player_state(&self) -> Result<()> {
        Ok(())
    }

    fn set_time_of_day(&self, _: u16) -> Result<()> {
        Ok(())
    }

    fn set_weather(&self, _: u16) -> Result<()> {
        Ok(())
    }
}

impl Entity for Nothing {
    fn handle(&self) -> EntityHandle {
        EntityHandle::default()
    }

    fn exists(&self) -> bool {
        true
    }

    fn position(&self) -> Result<Vec3> {
        Ok(Vec3::default())
    }

    fn heading(&self) -> Result<Heading> {
        Ok(Heading::default())
    }

    fn set_position(&self, _: Vec3) -> Result<()> {
        Ok(())
    }

    fn set_heading(&self, _: Heading) -> Result<()> {
        Ok(())
    }

    fn set_frozen(&self, _: bool) -> Result<()> {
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
        Ok(100.0)
    }

    fn set_health(&self, _: f32) -> Result<()> {
        Ok(())
    }

    fn is_dead(&self) -> Result<bool> {
        Ok(false)
    }
}

impl Ped for Nothing {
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

    fn put_in_vehicle(&self, _: EntityHandle, _: Seat) -> Result<()> {
        Ok(())
    }
}

impl Vehicle for Nothing {
    fn driver(&self) -> Result<Option<EntityHandle>> {
        Ok(None)
    }

    fn occupant(&self, _: Seat) -> Result<Option<EntityHandle>> {
        Ok(None)
    }

    fn seat_count(&self) -> Result<u8> {
        Ok(4)
    }
}
