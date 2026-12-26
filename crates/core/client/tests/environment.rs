//! The environment of the server in the game of a client (networking.md §4.1).

use std::sync::Mutex;
use std::time::Duration;

use sixm_client_core::Environment;
use sixm_game_api::{
    EntityHandle, EntityKind, Error, ModelKey, Ped, PedRequest, Result, SpawnId, SpawnStatus, Vec3,
    Vehicle, VehicleRequest, World,
};

const SECOND: Duration = Duration::from_secs(1);

/// A game that only has a sky.
struct Sky {
    calls: Mutex<Vec<(&'static str, u16)>>,
    answer: Mutex<Result<()>>,
}

impl Sky {
    fn new() -> Self {
        Self {
            calls: Mutex::default(),
            answer: Mutex::new(Ok(())),
        }
    }

    fn call(&self, name: &'static str, value: u16) -> Result<()> {
        self.calls.lock().expect("calls").push((name, value));
        *self.answer.lock().expect("answer")
    }

    fn answer(&self, answer: Result<()>) {
        *self.answer.lock().expect("answer") = answer;
    }

    /// The calls since the last time.
    fn calls(&self) -> Vec<(&'static str, u16)> {
        std::mem::take(&mut self.calls.lock().expect("calls"))
    }
}

impl World for Sky {
    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()> {
        self.call("time", minute_of_day)
    }

    fn set_weather(&self, weather_index: u16) -> Result<()> {
        self.call("weather", weather_index)
    }

    fn entity(&self, _: EntityHandle) -> Option<EntityKind> {
        None
    }

    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped> {
        Err(Error::UnknownEntity(handle))
    }

    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle> {
        Err(Error::UnknownEntity(handle))
    }

    fn request_model(&self, _: ModelKey) -> Result<()> {
        unimplemented!()
    }

    fn spawn_ped(&self, _: PedRequest) -> Result<SpawnId> {
        unimplemented!()
    }

    fn spawn_vehicle(&self, _: VehicleRequest) -> Result<SpawnId> {
        unimplemented!()
    }

    fn spawn_status(&self, _: SpawnId) -> SpawnStatus {
        unimplemented!()
    }

    fn delete(&self, _: EntityHandle) -> Result<()> {
        unimplemented!()
    }

    fn suppress_single_player_state(&self) -> Result<()> {
        unimplemented!()
    }

    fn request_collision(&self, _: Vec3) -> Result<()> {
        unimplemented!()
    }

    fn restore_single_player_state(&self) {
        unimplemented!()
    }
}

#[test]
fn environment_apply() {
    let game = Sky::new();
    let mut environment = Environment::new(1.0);
    environment.advance(SECOND);
    environment.apply(&game);
    assert_eq!(game.calls(), [], "the server said nothing yet");

    assert!(environment.receive(5, 600, 2));
    environment.apply(&game);
    assert_eq!(game.calls(), [("time", 600), ("weather", 2)]);
    environment.apply(&game);
    assert_eq!(game.calls(), [], "applied once");

    // Repeated, then overtaken.
    for version in [5, 4] {
        assert!(!environment.receive(version, 0, 9));
        environment.apply(&game);
        assert_eq!(game.calls(), []);
    }
    assert_eq!(environment.minute_of_day(), Some(600));

    assert!(environment.receive(6, 60, 2));
    environment.apply(&game);
    assert_eq!(game.calls(), [("time", 60)], "only what changed");
}

#[test]
fn the_clock_runs_between_messages() {
    let game = Sky::new();
    let mut environment = Environment::new(1.0);
    environment.receive(1, 1_438, 0);
    environment.apply(&game);
    game.calls();
    for _ in 0..192 {
        environment.advance(SECOND / 64);
        environment.apply(&game);
    }
    // Three minutes in 192 frames, past midnight.
    let minutes = game.calls();
    assert_eq!(minutes, [("time", 1_439), ("time", 0), ("time", 1)]);
}

/// A clock that is too slow is right again after a heartbeat, and one that agrees does not jump.
#[test]
fn a_heartbeat_corrects_the_clock() {
    let game = Sky::new();
    let mut environment = Environment::new(0.5);
    environment.receive(1, 600, 0);
    environment.advance(SECOND * 30);
    environment.apply(&game);
    assert_eq!(environment.minute_of_day(), Some(615));
    environment.receive(2, 630, 0);
    environment.apply(&game);
    assert_eq!(environment.minute_of_day(), Some(630));

    environment.advance(SECOND);
    environment.apply(&game);
    environment.receive(3, 630, 0);
    environment.advance(SECOND);
    environment.apply(&game);
    assert_eq!(
        environment.minute_of_day(),
        Some(631),
        "the half minute was kept"
    );
}

#[test]
fn a_build_without_the_natives_is_asked_once_per_change() {
    let game = Sky::new();
    game.answer(Err(Error::NotInBuild { native: "sky" }));
    let mut environment = Environment::new(1.0);
    environment.receive(1, 600, 2);
    for _ in 0..100 {
        environment.advance(SECOND);
        environment.apply(&game);
    }
    assert_eq!(game.calls(), [("time", 601), ("weather", 2)]);

    // A heartbeat is no change. The values are kept all the same.
    environment.receive(2, 700, 2);
    environment.apply(&game);
    assert_eq!(game.calls(), []);
    environment.receive(3, 700, 3);
    environment.apply(&game);
    assert_eq!(game.calls(), [("weather", 3)]);
    assert_eq!(environment.minute_of_day(), Some(700));
}

#[test]
fn a_game_that_is_loading_is_asked_again() {
    let game = Sky::new();
    game.answer(Err(Error::NotReady("sky")));
    let mut environment = Environment::new(1.0);
    environment.receive(1, 600, 2);
    environment.apply(&game);
    game.answer(Ok(()));
    environment.apply(&game);
    environment.apply(&game);
    let once = [("time", 600), ("weather", 2)];
    assert_eq!(game.calls(), [once, once].concat());
}
