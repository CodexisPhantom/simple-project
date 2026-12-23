//! The game as the core crates see it (game-adapter.md §11).

use std::sync::{Mutex, MutexGuard, PoisonError};

use sixm_game_api::{
    Camera, EntityHandle, Error, Player, PlayerState, Result, Seat, SpawnId, SpawnStatus, Vec3,
};

use crate::camera;
use crate::invoker::Invoker;
use crate::raw::Process;
use crate::spawn::{SpawnRequest, Spawner};

/// The running game. It answers during a tick, on the script thread, and refuses at any other time.
pub struct Gta6Game<P> {
    /// Only the script thread takes it for longer than a refusal, so nobody waits.
    invoker: Mutex<Invoker<P>>,
    spawner: Mutex<Spawner>,
}

impl<P: Process> Gta6Game<P> {
    /// The game that `invoker` calls and in which `spawner` creates.
    pub fn new(invoker: Invoker<P>, spawner: Spawner) -> Self {
        Self {
            invoker: Mutex::new(invoker),
            spawner: Mutex::new(spawner),
        }
    }

    /// The tick begins on this thread.
    ///
    /// # Safety
    /// As for [`Invoker::enter`].
    pub unsafe fn enter(&self) {
        // SAFETY: the caller is in the detour of the carrier.
        unsafe { self.invoker().enter() };
        self.spawner().next_tick();
    }

    /// The tick ends.
    pub fn leave(&self) {
        self.invoker().leave();
    }

    /// Asks for an entity. [`Self::spawn_status`] tells when it is there.
    pub fn spawn(&self, request: SpawnRequest) -> Result<SpawnId> {
        let Vec3 { x, y, z } = request.position;
        if ![x, y, z, request.heading.0].iter().all(|it| it.is_finite()) {
            return Err(Error::InvalidArgument("a position that is not finite"));
        }
        // The game has 64-bit keys, and the reference types them as 32. A cut one names no model, or
        // another one.
        if request.model.0 >> 32 == 0 {
            return Err(Error::InvalidArgument("a model key without its upper half"));
        }
        let id = self.spawner().spawn(request);
        id.ok_or(Error::NotReady("room for another spawn"))
    }

    /// How far a spawn is.
    pub fn spawn_status(&self, id: SpawnId) -> SpawnStatus {
        self.spawner().status(id)
    }

    /// How many spawns have a step to do in this tick.
    pub fn waiting_spawns(&self) -> usize {
        self.spawner().waiting()
    }

    /// The next of them does it.
    pub fn step_spawn(&self) {
        self.spawner().step_next(&mut self.invoker());
    }

    fn invoker(&self) -> MutexGuard<'_, Invoker<P>> {
        self.invoker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Taken before the invoker by whoever needs both.
    fn spawner(&self) -> MutexGuard<'_, Spawner> {
        self.spawner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn local_ped<P: Process>(invoker: &mut Invoker<P>) -> Result<EntityHandle> {
    invoker
        .player_ped()?
        .ok_or(Error::NotReady("the local ped"))
}

impl<P: Process> Player for Gta6Game<P> {
    fn ped(&self) -> Result<EntityHandle> {
        local_ped(&mut self.invoker())
    }

    fn state(&self) -> Result<PlayerState> {
        let mut invoker = self.invoker();
        let ped = local_ped(&mut invoker)?;
        Ok(invoker.player_state(ped)?)
    }

    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
        let mut invoker = self.invoker();
        let ped = local_ped(&mut invoker)?;
        Ok(invoker.seat_of(ped)?)
    }
}

impl<P: Process> Camera for Gta6Game<P> {
    fn position(&self) -> Result<Vec3> {
        Ok(self.invoker().camera_coords()?)
    }

    fn forward(&self) -> Result<Vec3> {
        Ok(camera::direction(self.invoker().camera_rotation()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_data::BuildData;
    use crate::cell::vector;
    use crate::spawn::SpawnMetrics;
    use crate::test_support::{PlainNative, RAW};
    use sixm_game_api::{EntityKind, Heading, ModelKey};
    use sixm_telemetry::SystemClock;
    use sixm_telemetry::metrics::Registry;
    use std::sync::Arc;

    fn game(natives: &[(&str, PlainNative)]) -> Gta6Game<crate::test_support::FakeProcess> {
        let data = BuildData::parse(RAW).expect("the committed file");
        let metrics = SpawnMetrics::register(&Registry::new()).expect("new names");
        let spawner = Spawner::new(&data, 0..1, metrics, Arc::new(SystemClock));
        Gta6Game::new(crate::test_support::game(natives), spawner)
    }

    #[test]
    fn truncated_model_key_is_detected() {
        let game = game(&[]);
        let request = |model| SpawnRequest {
            kind: EntityKind::Vehicle,
            model: ModelKey(model),
            position: Vec3::default(),
            heading: Heading(0.0),
        };
        let error = Error::InvalidArgument("a model key without its upper half");
        assert_eq!(game.spawn(request(0x3f95_9856)), Err(error));
        assert!(game.spawn(request(0x6b13_b6b4_3f95_9856)).is_ok());
    }

    #[test]
    fn a_spawn_waits_for_its_tick() {
        let game = game(&[("REQUEST_MODEL", |_, _| {})]);
        let mut request = SpawnRequest {
            kind: EntityKind::Ped,
            model: ModelKey(0x6b13_b6b4_3f95_9856),
            position: Vec3::default(),
            heading: Heading(0.0),
        };
        let id = game.spawn(request).expect("there is room");
        assert_eq!(game.waiting_spawns(), 0);
        // SAFETY: the natives are the ones of the test.
        unsafe { game.enter() };
        assert_eq!(game.waiting_spawns(), 1);
        game.step_spawn();
        assert_eq!(game.waiting_spawns(), 0);
        assert_eq!(game.spawn_status(id), SpawnStatus::Pending);
        request.position.x = f32::NAN;
        let error = Error::InvalidArgument("a position that is not finite");
        assert_eq!(game.spawn(request), Err(error));
    }

    #[test]
    fn without_a_ped_or_a_tick_the_player_is_not_ready() {
        let game = game(&[("PLAYER_PED_ID", |_, _| {})]);
        assert_eq!(game.state(), Err(Error::NotReady("the local ped")));
        assert_eq!(game.in_vehicle(), Err(Error::NotReady("the local ped")));
        game.leave();
        let error = Error::NotReady("the script thread of the game");
        assert_eq!(Player::ped(&game), Err(error));
    }

    #[test]
    fn the_camera_is_the_one_the_player_looks_through() {
        let game = game(&[
            ("GET_FINAL_RENDERED_CAM_COORD", |args, ret| {
                assert!(args.is_empty());
                ret[..2].copy_from_slice(&vector(Vec3 {
                    x: 7.0,
                    y: 8.0,
                    z: 9.0,
                }));
            }),
            ("GET_FINAL_RENDERED_CAM_ROT", |args, ret| {
                assert_eq!(args, [2]);
                ret[..2].copy_from_slice(&vector(Vec3 {
                    x: 90.0,
                    ..Vec3::default()
                }));
            }),
        ]);
        assert_eq!(game.position().map(|it| it.z), Ok(9.0));
        assert_eq!(game.forward().map(|it| it.z), Ok(1.0));
    }
}
