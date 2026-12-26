use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use sixm_game_api::fake::FakeGame;
use sixm_game_api::{EntityKind, Heading, ModelKey};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;

use super::*;
use crate::build_data::BuildData;
use crate::cell::{Cell, vector};
use crate::invoker::NativeContext;
use crate::saves::{SaveHold, SaveWay};
use crate::spawn::SpawnMetrics;
use crate::test_support::{self, FakeProcess, PlainNative, RAW, native_address};

fn game(natives: &[(&str, PlainNative)]) -> Gta6Game<FakeProcess> {
    let data = BuildData::parse(RAW).expect("the committed file");
    let metrics = SpawnMetrics::register(&Registry::new()).expect("new names");
    let spawner = Spawner::new(&data, 0..1, metrics, Arc::new(SystemClock));
    let fake = Arc::new(FakeGame::new(
        Arc::new(SystemClock),
        ModelKey(0),
        Vec3::default(),
    ));
    let host = Host {
        input: fake.clone(),
        tick: fake.clone(),
        frame: fake,
    };
    Gta6Game::new(test_support::game(natives), spawner, host)
}

#[test]
fn the_core_gets_every_part_of_the_game() {
    let real = game(&[("PLAYER_PED_ID", |_, _| {})]);
    let game: &dyn Game = &real;
    // The script thread is not here yet, and with it the player.
    assert!(matches!(game.player().err(), Some(Error::NotReady(_))));
    game.input().capture().expect("the made-up one");
    assert!(game.input().captured());
    assert!(game.tick().elected());
    assert!(!game.frame().budget_left().is_zero());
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

const PED: EntityHandle = EntityHandle { a: 0x11, b: 0x12 };
const OTHER: EntityHandle = EntityHandle { a: 0x13, b: 0x14 };
const CAR: EntityHandle = EntityHandle { a: 0x21, b: 0x22 };

/// What the game was asked for since a test began.
#[derive(Default)]
struct Told {
    is_gone: AtomicBool,
    looks: AtomicU32,
    deletes: AtomicU32,
}

/// A game in which a ped, another one and a car were created.
fn street(natives: &[(&str, PlainNative)]) -> (Gta6Game<FakeProcess>, Arc<Told>) {
    let known: [(&str, PlainNative); 2] = [
        ("DOES_ENTITY_EXIST", |_, _| {}),
        ("DELETE_ENTITY", |_, _| {}),
    ];
    let natives: Vec<_> = natives.iter().copied().chain(known).collect();
    let (game, told) = (game(&natives), Arc::new(Told::default()));
    {
        let state = &mut *game.shared.state();
        for (kind, entity) in [
            (EntityKind::Ped, PED),
            (EntityKind::Ped, OTHER),
            (EntityKind::Vehicle, CAR),
        ] {
            state.entities.add(kind, entity);
        }
        let natives = &mut state.invoker.process_mut().natives;
        let seen = Arc::clone(&told);
        let exists = move |_: &_, _: &mut [Cell], ret: &mut [Cell]| {
            seen.looks.fetch_add(1, Ordering::Relaxed);
            ret[0] = u64::from(!seen.is_gone.load(Ordering::Relaxed));
        };
        natives.insert(native_address("DOES_ENTITY_EXIST"), Box::new(exists));
        let seen = Arc::clone(&told);
        let delete = move |_: &_, _: &mut [Cell], _: &mut [Cell]| {
            seen.deletes.fetch_add(1, Ordering::Relaxed);
        };
        natives.insert(native_address("DELETE_ENTITY"), Box::new(delete));
    }
    (game, told)
}

/// Ticks in which everything that is to go is looked at.
fn ticks(game: &Gta6Game<FakeProcess>, count: u64) {
    for _ in 0..count {
        // SAFETY: the natives are the ones of the test.
        unsafe { game.enter() };
        while game.waiting_deletes() > 0 {
            game.step_delete();
        }
    }
}

fn count(counter: &AtomicU32) -> u32 {
    counter.load(Ordering::Relaxed)
}

#[test]
fn delete_of_an_unknown_handle_returns_a_typed_error() {
    let (game, told) = street(&[("PLAYER_PED_ID", |_, _| {})]);
    let stranger = EntityHandle { a: 0x99, b: 0 };
    let error = Error::UnknownEntity(stranger);
    assert_eq!(game.delete(stranger), Err(error));
    assert_eq!(World::ped(&game, stranger).err(), Some(error));
    assert_eq!(game.entity(stranger), None);
    assert_eq!(count(&told.deletes), 0);
}

#[test]
fn delete_twice_is_refused() {
    let (game, told) = street(&[("PLAYER_PED_ID", |_, _| {})]);
    game.delete(PED).expect("it is there");
    assert_eq!(game.delete(PED), Err(Error::UnknownEntity(PED)));
    // Nobody moves it any more either.
    assert_eq!(
        World::ped(&game, PED).err(),
        Some(Error::UnknownEntity(PED))
    );
    ticks(&game, 3);
    assert_eq!(count(&told.deletes), 1);
    told.is_gone.store(true, Ordering::Relaxed);
    ticks(&game, 1);
    assert_eq!(game.shared.state().leaving.len(), 0);
}

#[test]
fn entity_surviving_the_poll_is_logged_and_not_retried() {
    let (game, told) = street(&[("PLAYER_PED_ID", |_, _| {})]);
    game.delete(CAR).expect("it is there");
    // The first tick tells the game, and the others look.
    ticks(&game, FAREWELL);
    assert_eq!(game.shared.state().leaving.len(), 1);
    ticks(&game, 1);
    assert_eq!(game.shared.state().leaving.len(), 0);
    ticks(&game, 10);
    assert_eq!(count(&told.deletes), 1);
    assert_eq!(u64::from(count(&told.looks)), FAREWELL);
}

/// Whoever deletes knows only entities that are there. One that is still being created has no handle, so
/// there is nothing to wait for.
#[test]
fn a_delete_does_not_touch_what_is_being_created() {
    let (game, told) = street(&[("REQUEST_MODEL", |_, _| {})]);
    let request = SpawnRequest {
        kind: EntityKind::Ped,
        model: ModelKey(0x6b13_b6b4_3f95_9856),
        position: Vec3::default(),
        heading: Heading(0.0),
    };
    let id = game.spawn(request).expect("there is room");
    game.delete(PED).expect("it is there");
    ticks(&game, 5);
    assert_eq!(game.spawn_status(id), SpawnStatus::Pending);
    assert_eq!(count(&told.deletes), 1);
}

#[test]
fn an_entity_is_looked_for_once_in_a_tick() {
    let (game, told) = street(&[
        ("PLAYER_PED_ID", |_, _| {}),
        ("SET_ENTITY_COORDS_NO_OFFSET", |args, _| {
            assert_eq!(args[..2], [PED.a, PED.b]);
        }),
        ("SET_ENTITY_HEADING", |_, _| {}),
    ]);
    ticks(&game, 1);
    let ped = World::ped(&game, PED).expect("it is there");
    for _ in 0..3 {
        ped.set_position(Vec3::default()).expect("it is there");
        ped.set_heading(Heading(1.0)).expect("it is there");
    }
    assert_eq!(count(&told.looks), 1);
    // The game took it away. No native gets its handle again.
    told.is_gone.store(true, Ordering::Relaxed);
    ticks(&game, 1);
    assert!(!ped.exists());
    let error = Error::UnknownEntity(PED);
    assert_eq!(World::ped(&game, PED).err(), Some(error));
    assert!(ped.set_position(Vec3::default()).is_err());
}

#[test]
fn holding_the_ped_passes_the_cells_of_the_build() {
    let (game, _) = street(&[
        ("PLAYER_PED_ID", |_, _| {}),
        ("FREEZE_ENTITY_POSITION", |_, _| {}),
        ("HAS_COLLISION_LOADED_AROUND_ENTITY", |_, ret| ret[0] = 1),
        ("REQUEST_COLLISION_AT_COORD", |_, _| {}),
    ]);
    let calls = record(
        &game,
        &["FREEZE_ENTITY_POSITION", "REQUEST_COLLISION_AT_COORD"],
    );
    ticks(&game, 1);
    let at = Vec3 {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    };
    let ped = World::ped(&game, PED).expect("it is there");
    ped.set_frozen(true).expect("measured");
    assert!(ped.is_collision_loaded().expect("measured"));
    ped.set_frozen(false).expect("measured");
    game.request_collision(at).expect("measured");
    assert_eq!(
        *calls.lock().expect("unpoisoned"),
        [
            ("FREEZE_ENTITY_POSITION", vec![PED.a, PED.b, 1]),
            ("FREEZE_ENTITY_POSITION", vec![PED.a, PED.b, 0]),
            ("REQUEST_COLLISION_AT_COORD", vector(at).to_vec()),
        ]
    );
}

#[test]
fn what_is_no_position_or_of_the_other_kind_is_refused() {
    let (game, _) = street(&[]);
    let kind = Error::InvalidArgument("an entity of the other kind");
    assert_eq!(World::ped(&game, CAR).err(), Some(kind));
    assert_eq!(game.vehicle(PED).err(), Some(kind));
    let ped = World::ped(&game, PED).expect("it is there");
    let nowhere = Vec3 {
        z: f32::INFINITY,
        ..Vec3::default()
    };
    for refused in [
        ped.set_position(nowhere),
        ped.set_heading(Heading(f32::NAN)),
        ped.set_health(f32::NAN),
        ped.put_in_vehicle(OTHER, Seat::Driver),
    ] {
        assert!(matches!(refused, Err(Error::InvalidArgument(_))));
    }
}

/// The ped nobody created is known as well, once somebody asks for it.
#[test]
fn the_local_ped_is_an_entity() {
    let (game, _) = street(&[("PLAYER_PED_ID", |_, ret| {
        ret[..2].copy_from_slice(&[0x31, 0x32]);
    })]);
    let local = Player::ped(&game).expect("a ped");
    assert_eq!(game.entity(local), Some(EntityKind::Ped));
    assert_eq!(
        World::ped(&game, local).expect("it is there").handle(),
        local
    );
}

#[test]
fn driver_seat_is_minus_one_seat() {
    let (game, _) = street(&[
        ("GET_PED_IN_VEHICLE_SEAT", |args, ret| {
            assert_eq!(args[..2], [CAR.a, CAR.b]);
            // Someone sits beside the driver.
            if args[2] == 0 {
                ret[..2].copy_from_slice(&[OTHER.a, OTHER.b]);
            }
        }),
        ("SET_PED_INTO_VEHICLE", |args, _| {
            assert_eq!(args, [PED.a, PED.b, CAR.a, CAR.b, 0xffff_ffff]);
        }),
        ("GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS", |_, ret| ret[0] = 3),
    ]);
    let (ped, car) = (World::ped(&game, PED), game.vehicle(CAR));
    let (ped, car) = (ped.expect("a ped"), car.expect("a car"));
    assert_eq!(ped.put_in_vehicle(CAR, Seat::Driver), Ok(()));
    let taken = Error::InvalidArgument("an occupied seat");
    assert_eq!(ped.put_in_vehicle(CAR, Seat::FrontRight), Err(taken));
    assert_eq!(car.driver(), Ok(None));
    assert_eq!(car.occupant(Seat::FrontRight), Ok(Some(OTHER)));
    assert_eq!(car.seat_count(), Ok(4));
}

#[test]
fn health_is_a_whole_number_of_the_game() {
    let (game, _) = street(&[
        ("GET_ENTITY_HEALTH", |_, ret| ret[0] = 0xffff_ffff),
        ("SET_ENTITY_HEALTH", |args, _| {
            assert_eq!(args, [PED.a, PED.b, 150, 0, 0, 0, 0]);
        }),
    ]);
    let ped = World::ped(&game, PED).expect("it is there");
    assert_eq!(ped.health(), Ok(-1.0));
    assert_eq!(ped.set_health(149.6), Ok(()));
}

/// Every call of the natives `names`, with its cells.
fn record(game: &Gta6Game<FakeProcess>, names: &[&'static str]) -> Arc<Mutex<Vec<Called>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let state = &mut *game.shared.state();
    for &name in names {
        let seen = Arc::clone(&calls);
        let call = move |_: &_, args: &mut [Cell], _: &mut [Cell]| {
            seen.lock().expect("unpoisoned").push((name, args.to_vec()));
        };
        let natives = &mut state.invoker.process_mut().natives;
        natives.insert(native_address(name), Box::new(call));
    }
    calls
}

type Called = (&'static str, Vec<Cell>);

const ENVIRONMENT: [(&str, PlainNative); 5] = [
    ("GET_CLOCK_HOURS", |_, ret| ret[0] = 21),
    ("GET_CLOCK_MINUTES", |_, ret| ret[0] = 45),
    ("SET_CLOCK_TIME", |_, _| {}),
    ("SET_WEATHER_TYPE", |_, _| {}),
    ("CLEAR_WEATHER_TYPE_PERSIST", |_, _| {}),
];

#[test]
fn environment_apply_passes_the_cells_of_the_build() {
    let game = game(&ENVIRONMENT);
    let calls = record(&game, &["SET_CLOCK_TIME", "SET_WEATHER_TYPE"]);
    game.set_time_of_day(14 * 60 + 35).expect("measured");
    game.set_weather(7).expect("measured");
    assert_eq!(
        *calls.lock().expect("unpoisoned"),
        [
            ("SET_CLOCK_TIME", vec![14, 35, 0, 0]),
            ("SET_WEATHER_TYPE", vec![0xfa4d_667f, 1, 1, 1, 0, 1, 0]),
        ]
    );
}

#[test]
fn environment_apply_refuses_before_any_call() {
    let game = game(&ENVIRONMENT);
    let calls = record(&game, &["SET_CLOCK_TIME", "SET_WEATHER_TYPE"]);
    let error = Error::InvalidArgument("a minute past the end of the day");
    assert_eq!(game.set_time_of_day(24 * 60), Err(error));
    let error = Error::InvalidArgument("a weather this build does not name");
    assert_eq!(game.set_weather(11), Err(error));
    assert!(calls.lock().expect("unpoisoned").is_empty());
}

#[test]
fn environment_apply_without_the_native_is_not_in_build() {
    let game = game(&[]);
    let native = "set_time_of_day";
    assert_eq!(game.set_time_of_day(0), Err(Error::NotInBuild { native }));
    let native = "set_weather";
    assert_eq!(game.set_weather(0), Err(Error::NotInBuild { native }));
}

/// What gives the game back what lasts.
const BACK: [&str; 3] = [
    "SET_MAX_WANTED_LEVEL",
    "CLEAR_WEATHER_TYPE_PERSIST",
    "SET_CLOCK_TIME",
];

const WORLD: [&str; 7] = [
    "SET_PED_DENSITY_MULTIPLIER_THIS_FRAME",
    "SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME",
    "SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "SET_MAX_WANTED_LEVEL",
    "CLEAR_PLAYER_WANTED_LEVEL",
];

/// A game that has every native of the slots, with a cap of 3 stars at 21:45, and a ped if `ped`.
fn world(ped: bool) -> (Gta6Game<FakeProcess>, Arc<Mutex<Vec<Called>>>) {
    let player: PlainNative = if ped {
        |_, ret| ret[..2].copy_from_slice(&[PED.a, PED.b])
    } else {
        |_, _| {}
    };
    let mut names = WORLD.to_vec();
    names.extend(["SET_WEATHER_TYPE", BACK[1], BACK[2]]);
    let mut natives: Vec<(&str, PlainNative)> = names
        .iter()
        .map(|&name| (name, (|_, _| {}) as PlainNative))
        .collect();
    natives.push(("PLAYER_PED_ID", player));
    natives.push(("GET_MAX_WANTED_LEVEL", |_, ret| ret[0] = 3));
    natives.push(("GET_CLOCK_HOURS", |_, ret| ret[0] = 21));
    natives.push(("GET_CLOCK_MINUTES", |_, ret| ret[0] = 45));
    let game = game(&natives);
    let calls = record(&game, &names);
    (game, calls)
}

/// One tick of a client that asks for an empty world, and the polls of it.
fn held_tick(game: &Gta6Game<FakeProcess>) -> Result<()> {
    // SAFETY: the natives are the ones of the test.
    unsafe { game.enter() };
    let asked = game.suppress_single_player_state();
    while game.waiting_spawns() > 0 {
        game.step_spawn();
    }
    asked
}

/// One tick in which nobody asks, and the polls of it.
fn free_tick(game: &Gta6Game<FakeProcess>) {
    // SAFETY: the natives are the ones of the test.
    unsafe { game.enter() };
    while game.waiting_spawns() > 0 {
        game.step_spawn();
    }
}

fn taken(calls: &Mutex<Vec<Called>>) -> Vec<Called> {
    std::mem::take(&mut *calls.lock().expect("unpoisoned"))
}

#[test]
fn suppression_slots_pass_the_cells_of_the_build() {
    let (game, calls) = world(true);
    let native = "story_triggers";
    assert_eq!(held_tick(&game), Err(Error::NotInBuild { native }));
    let cells = [
        vec![0],
        vec![0],
        vec![0],
        vec![0],
        vec![0],
        vec![0],
        vec![PED.a, PED.b],
    ];
    let expected: Vec<Called> = WORLD.into_iter().zip(cells).collect();
    assert_eq!(taken(&calls), expected);
    // All but the cap is made in every frame, the cap half a second later.
    let every_frame = [&expected[..5], &expected[6..]].concat();
    for _ in 0..29 {
        held_tick(&game).expect_err("still");
        assert_eq!(taken(&calls), every_frame);
    }
    held_tick(&game).expect_err("still");
    assert_eq!(taken(&calls), expected);
}

#[test]
fn suppression_slots_give_back_what_lasts_as_it_was() {
    let (game, calls) = world(true);
    // SAFETY: the natives are the ones of the test.
    unsafe { game.enter() };
    game.set_time_of_day(10 * 60).expect("measured");
    game.set_weather(4).expect("measured");
    held_tick(&game).expect_err("two to measure");
    taken(&calls);
    game.restore_single_player_state();
    free_tick(&game);
    let back = [
        (BACK[0], vec![3]),
        (BACK[1], vec![]),
        (BACK[2], vec![21, 45, 0, 0]),
    ];
    assert_eq!(taken(&calls), back);
    free_tick(&game);
    assert_eq!(taken(&calls), []);
    // Held again, everything is made at once.
    held_tick(&game).expect_err("two to measure");
    assert_eq!(taken(&calls).len(), WORLD.len());
}

#[test]
fn suppression_slots_give_back_nothing_that_was_not_taken() {
    let (game, calls) = world(true);
    game.restore_single_player_state();
    free_tick(&game);
    assert_eq!(taken(&calls), []);
}

#[test]
fn suppression_slots_are_held_only_while_asked_for() {
    let (game, calls) = world(true);
    held_tick(&game).expect_err("two to measure");
    taken(&calls);
    free_tick(&game);
    assert_eq!(taken(&calls), []);
}

#[test]
fn suppression_slots_wait_for_a_ped_where_they_need_one() {
    let (game, calls) = world(false);
    held_tick(&game).expect_err("two to measure");
    let made: Vec<_> = taken(&calls).into_iter().map(|(name, _)| name).collect();
    assert_eq!(made, WORLD[..6]);
}

#[test]
fn suppression_slots_give_the_weather_again() {
    let (game, calls) = world(true);
    // SAFETY: the natives are the ones of the test.
    unsafe { game.enter() };
    game.set_weather(4).expect("measured");
    let weather = taken(&calls);
    held_tick(&game).expect_err("two to measure");
    assert_eq!(taken(&calls).last(), weather.first());
    held_tick(&game).expect_err("two to measure");
    let again = taken(&calls);
    assert!(again.iter().all(|(name, _)| *name != "SET_WEATHER_TYPE"));
}

#[test]
fn suppression_slots_without_natives_are_not_in_build() {
    let game = game(&[]);
    // SAFETY: the natives are the ones of the test.
    unsafe { game.enter() };
    let native = "ambient_peds";
    let asked = game.suppress_single_player_state();
    assert_eq!(asked, Err(Error::NotInBuild { native }));
    game.step_spawn();
}

const SAVES: [&str; 2] = ["_QUEUE_SAVEGAME_OPERATION", "_0xC558FB942845F764"];

/// A game with the two save natives, which take a save as long as `takes` says so, and the hold of
/// its saves.
fn saving(
    takes: bool,
) -> (
    Gta6Game<FakeProcess>,
    Arc<SaveHold>,
    Arc<Mutex<Vec<Called>>>,
) {
    let saves = Arc::new(SaveHold::default());
    let natives: [(&str, PlainNative); 2] = SAVES.map(|name| (name, (|_, _| {}) as PlainNative));
    let game = game(&natives).with_saves(Arc::clone(&saves));
    let calls = Arc::new(Mutex::new(Vec::new()));
    for name in SAVES {
        let seen = Arc::clone(&calls);
        let call = move |_: &_, args: &mut [Cell], ret: &mut [Cell]| {
            seen.lock().expect("unpoisoned").push((name, args.to_vec()));
            ret[0] = u64::from(takes);
        };
        let state = &mut *game.shared.state();
        let natives = &mut state.invoker.process_mut().natives;
        natives.insert(native_address(name), Box::new(call));
    }
    (game, saves, calls)
}

/// A script calls a save native, as the detour of `sixm-host` passes it on. Gives whether the
/// native is not to run, and what it then answers.
fn script_saves(saves: &SaveHold, way: SaveWay, argc: i32, operation: Cell) -> (bool, Cell) {
    let (mut args, mut ret) = ([operation], [0]);
    let mut context = NativeContext {
        args: args.as_mut_ptr(),
        ret: ret.as_mut_ptr(),
        argc,
        retc: 1,
    };
    // SAFETY: a context with its cells.
    let is_held = unsafe { saves.script_save(way, std::ptr::from_mut(&mut context).cast()) };
    (is_held, ret[0])
}

#[test]
fn a_save_of_the_game_waits_until_the_player_has_the_world_back() {
    let (game, saves, calls) = saving(true);
    // Not connected, the game is as it was.
    assert_eq!(script_saves(&saves, SaveWay::Queue, 1, 0), (false, 0));
    assert!(!saves.refuses_pause_save(0));

    held_tick(&game).expect_err("nothing else is there");
    assert_eq!(script_saves(&saves, SaveWay::Queue, 1, 1), (true, 1));
    assert_eq!(script_saves(&saves, SaveWay::Autosave, 0, 0), (true, 1));
    // An operation that is no save, and a probe for the id of the native.
    assert_eq!(script_saves(&saves, SaveWay::Queue, 1, 2), (false, 0));
    assert_eq!(script_saves(&saves, SaveWay::Autosave, -1, 0), (false, 0));
    assert!(saves.refuses_pause_save(0));
    assert!(!saves.refuses_pause_save(1), "loading is not saving");
    held_tick(&game).expect_err("nothing else is there");
    assert_eq!(taken(&calls), []);

    game.restore_single_player_state();
    assert!(saves.is_held(), "the world is not back yet");
    free_tick(&game);
    assert!(!saves.is_held());
    assert_eq!(taken(&calls), [], "not in the tick that gives it back");
    free_tick(&game);
    assert_eq!(taken(&calls), [(SAVES[0], vec![1])]);
    free_tick(&game);
    assert_eq!(taken(&calls), [(SAVES[1], vec![])]);
    free_tick(&game);
    assert_eq!(taken(&calls), []);
}

#[test]
fn a_held_save_that_the_game_does_not_take_is_dropped_in_the_end() {
    let (game, saves, calls) = saving(false);
    held_tick(&game).expect_err("nothing else is there");
    script_saves(&saves, SaveWay::Autosave, 0, 0);
    game.restore_single_player_state();
    for _ in 0..SAVE_TRIES + 10 {
        free_tick(&game);
    }
    assert_eq!(taken(&calls).len(), SAVE_TRIES as usize, "once in a tick");
}

#[test]
fn saves_count_as_held_only_when_every_way_is_detoured() {
    let saves = Arc::new(SaveHold::default());
    for way in SaveWay::ALL {
        assert!(!saves.is_complete());
        saves.detoured(way);
    }
    assert!(saves.is_complete());
}
