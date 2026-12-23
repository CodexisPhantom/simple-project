use sixm_telemetry::VirtualClock;

use super::*;
use crate::Key;

const FRAME_US: i64 = 16_667;

fn game() -> (Arc<VirtualClock>, FakeGame) {
    let clock = Arc::new(VirtualClock::new(5_000, 0));
    let game = FakeGame::new(clock.clone(), ModelKey(7), Vec3::default());
    (clock, game)
}

fn frame(clock: &VirtualClock, game: &FakeGame) {
    clock.advance(FRAME_US);
    game.advance();
}

fn spawn(game: &FakeGame, clock: &VirtualClock, kind: EntityKind) -> EntityHandle {
    let (model, position, heading) = (ModelKey(9), Vec3::default(), Heading(90.0));
    let id = match kind {
        EntityKind::Ped => game.spawn_ped(PedRequest {
            model,
            position,
            heading,
        }),
        EntityKind::Vehicle => game.spawn_vehicle(VehicleRequest {
            model,
            position,
            heading,
        }),
    };
    let id = id.expect("room");
    assert_eq!(game.spawn_status(id), SpawnStatus::Pending);
    frame(clock, game);
    let SpawnStatus::Done(handle) = game.spawn_status(id) else {
        panic!("not spawned");
    };
    handle
}

/// Sixty ticks of a walk that turns, through the traits only.
fn walk_a_curve() -> Vec<Vec3> {
    let (clock, game) = game();
    let ped = Player::ped(&game).expect("a ped");
    let positions = (0..60).map(|tick| {
        game.steer(Controls {
            move_axis: [0.1, 0.3],
            heading: Heading(tick as f32 * 3.0),
        });
        clock.advance(33_333);
        game.advance();
        let ped = game.world().ped(ped).expect("a ped");
        ped.position().expect("exists")
    });
    positions.collect()
}

#[test]
fn the_same_input_gives_the_same_walk() {
    let walked = walk_a_curve();
    assert_eq!(walked, walk_a_curve());
    let start_and_end = [walked[0], walked[59]];
    assert_ne!(start_and_end[0], start_and_end[1]);
    // As far as its speed takes it, whatever the direction.
    let speed = 0.1_f32.hypot(0.3) * SPRINT_SPEED;
    for pair in walked.windows(2) {
        let step = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
        assert!((step - speed / 30.0).abs() < 1e-4, "{step}");
    }
}

#[test]
fn forward_is_where_the_player_looks() {
    // The heading, then where one second forward and one to the right end.
    let cases = [
        (0.0, [0.0, SPRINT_SPEED], [SPRINT_SPEED, 0.0]),
        (90.0, [-SPRINT_SPEED, 0.0], [0.0, SPRINT_SPEED]),
        (180.0, [0.0, -SPRINT_SPEED], [-SPRINT_SPEED, 0.0]),
    ];
    for (heading, forward, right) in cases {
        for (move_axis, expected) in [([0.0, 5.0], forward), ([1.0, 0.0], right)] {
            let (clock, game) = game();
            game.steer(Controls {
                move_axis,
                heading: Heading(heading),
            });
            clock.advance(1_000_000);
            game.advance();
            let state = game.player().and_then(Player::state).expect("a ped");
            let off = (state.position.x - expected[0]).hypot(state.position.y - expected[1]);
            assert!(off < 1e-3, "{heading} {move_axis:?}: {:?}", state.position);
            assert_eq!(state.movement, MovementState(1.0));
        }
    }
}

#[test]
fn a_captured_player_stands_still() {
    let (clock, game) = game();
    game.steer(Controls {
        move_axis: [0.0, 1.0],
        ..Controls::default()
    });
    game.input().capture().expect("captured");
    frame(&clock, &game);
    let state = Player::state(&game).expect("a ped");
    assert_eq!(state.position, Vec3::default());
    game.input().release().expect("released");
    frame(&clock, &game);
    assert!(Player::state(&game).expect("a ped").position.y > 0.1);
}

#[test]
fn a_deleted_entity_is_unknown_even_when_its_place_is_used_again() {
    let (clock, game) = game();
    let old = spawn(&game, &clock, EntityKind::Ped);
    assert_eq!(game.model(old), Ok(ModelKey(9)));
    game.world().delete(old).expect("exists");
    let new = spawn(&game, &clock, EntityKind::Vehicle);
    assert_eq!((old.a, game.entity_count()), (new.a, 2));

    assert_eq!(game.entity(old), None);
    assert_eq!(game.world().ped(old).err(), Some(Error::UnknownEntity(old)));
    assert_eq!(game.delete(old), Err(Error::UnknownEntity(old)));
    assert_eq!(game.entity(new), Some(EntityKind::Vehicle));
    assert!(game.world().ped(new).is_err(), "it is a vehicle");
    assert_eq!(game.entity(EntityHandle::default()), None);
}

#[test]
fn a_full_pool_refuses_a_spawn_until_something_goes() {
    let (clock, game) = game();
    let request = PedRequest {
        model: ModelKey(1),
        position: Vec3::default(),
        heading: Heading(0.0),
    };
    let spawned = (0..).map_while(|_| game.spawn_ped(request).ok()).count();
    assert_eq!(spawned, POOL - 1);
    frame(&clock, &game);
    assert_eq!(game.entity_count(), POOL);
    game.delete(Player::ped(&game).expect("a ped"))
        .expect("exists");
    assert!(game.spawn_ped(request).is_err(), "that place is reserved");
    assert_eq!(
        Player::ped(&game),
        Err(Error::NotReady("the local ped")),
        "until the client puts it back"
    );
    let any = game.state().handle(5);
    game.delete(any).expect("exists");
    assert!(game.spawn_ped(request).is_ok());
}

#[test]
fn occupants_go_where_their_vehicle_goes() {
    let (clock, game) = game();
    let car = spawn(&game, &clock, EntityKind::Vehicle);
    let other = spawn(&game, &clock, EntityKind::Ped);
    let me = Player::ped(&game).expect("a ped");
    let (me_ped, other_ped) = (
        game.world().ped(me).expect("a ped"),
        game.world().ped(other).expect("a ped"),
    );
    let vehicle = game.world().vehicle(car).expect("a vehicle");
    me_ped.put_in_vehicle(car, Seat::Driver).expect("free");
    assert!(other_ped.put_in_vehicle(car, Seat::Driver).is_err());
    assert!(other_ped.put_in_vehicle(me, Seat::Driver).is_err());
    other_ped.put_in_vehicle(car, Seat::RearLeft).expect("free");
    assert_eq!(vehicle.driver(), Ok(Some(me)));
    assert_eq!(vehicle.occupant(Seat::RearLeft), Ok(Some(other)));
    assert_eq!(vehicle.occupant(Seat::FrontRight), Ok(None));
    assert_eq!(game.in_vehicle(), Ok(Some((car, Seat::Driver))));

    let there = Vec3 {
        x: 30.0,
        y: 4.0,
        z: 1.0,
    };
    vehicle.set_position(there).expect("exists");
    assert_eq!(me_ped.position(), Ok(there));
    // Changing seats leaves the first one empty, and moving a ped takes it out.
    me_ped.put_in_vehicle(car, Seat::FrontRight).expect("free");
    assert_eq!(vehicle.driver(), Ok(None));
    other_ped.set_position(Vec3::default()).expect("exists");
    assert_eq!(vehicle.occupant(Seat::RearLeft), Ok(None));
    game.delete(car).expect("exists");
    assert_eq!(me_ped.is_in_vehicle(), Ok(false));
    assert_eq!(me_ped.position(), Ok(there));
}

#[test]
fn the_driver_moves_the_vehicle_and_all_in_it() {
    let (clock, game) = game();
    let car = spawn(&game, &clock, EntityKind::Vehicle);
    let other = spawn(&game, &clock, EntityKind::Ped);
    let (vehicle, other) = (game.world().vehicle(car), game.world().ped(other));
    let (vehicle, other) = (vehicle.expect("a vehicle"), other.expect("a ped"));
    let me = game.world().ped(Player::ped(&game).expect("a ped"));
    let me = me.expect("a ped");
    other
        .put_in_vehicle(car, Seat::FrontRight)
        .expect("a free seat");
    game.steer(Controls {
        move_axis: [0.0, 1.0],
        heading: Heading(0.0),
    });
    let second = || {
        clock.advance(1_000_000);
        game.advance();
        vehicle.position().expect("exists")
    };

    // Only a driver drives.
    me.put_in_vehicle(car, Seat::RearLeft).expect("a free seat");
    assert_eq!(second(), Vec3::default());
    me.put_in_vehicle(car, Seat::Driver).expect("a free seat");
    let there = second();
    assert_eq!(
        there,
        Vec3 {
            y: DRIVE_SPEED,
            ..Vec3::default()
        }
    );
    assert_eq!(vehicle.speed(), Ok(DRIVE_SPEED));
    for ped in [me, other] {
        assert_eq!(ped.position(), Ok(there));
        assert_eq!(ped.velocity(), Ok(there), "a second of it");
    }

    // Who captured the input holds nothing down.
    game.input().capture().expect("captured");
    assert_eq!(second(), there);
    assert_eq!(vehicle.speed(), Ok(0.0));
}

#[test]
fn events_wait_for_their_reader_and_never_grow_its_buffer() {
    let (_, game) = game();
    for key in 0..PENDING_EVENTS as u16 + 2 {
        game.push_event(InputEvent::KeyDown(Key(key)));
    }
    let mut out = Vec::with_capacity(4);
    let capacity = out.capacity();
    assert_eq!(game.input().drain(&mut out), capacity);
    assert_eq!(game.input().drain(&mut out), 0);
    assert_eq!(out.capacity(), capacity);
    assert_eq!(
        out[0],
        InputEvent::KeyDown(Key(2)),
        "the oldest two are lost"
    );
}

#[test]
fn nonsense_is_refused() {
    let (_, game) = game();
    let nowhere = Vec3 {
        x: f32::NAN,
        ..Vec3::default()
    };
    let me = game.world().ped(Player::ped(&game).expect("a ped"));
    let me = me.expect("a ped");
    assert!(me.set_position(nowhere).is_err());
    assert!(me.set_heading(Heading(f32::INFINITY)).is_err());
    assert!(me.set_health(f32::NAN).is_err());
    assert_eq!(me.health(), Ok(HEALTH));
    me.set_health(20.0).expect("valid");
    assert_eq!(me.health(), Ok(20.0));
    assert!(game.set_time_of_day(1_440).is_err());
    game.set_time_of_day(1_439).expect("valid");
    game.set_weather(3).expect("valid");
    let sky = Sky {
        minute_of_day: Some(1_439),
        weather: Some(3),
    };
    assert_eq!(game.sky(), sky);
    // A stick that is broken does not move anyone.
    game.steer(Controls {
        move_axis: [f32::NAN, 1.0],
        ..Controls::default()
    });
    game.advance();
    assert_eq!(me.position(), Ok(Vec3::default()));
}

#[test]
fn every_trait_answers() {
    let (clock, game) = game();
    frame(&clock, &game);
    let game: &dyn Game = &game;
    assert_eq!(game.tick().frame(), 1);
    assert!(game.tick().elected() && game.tick().thread() != 0);
    assert_eq!(game.frame().presented(), 1);
    assert!(game.frame().budget_left() > Duration::ZERO);
    assert_eq!(game.camera().position().map(|eyes| eyes.z), Ok(EYES));
    assert_eq!(game.camera().forward().map(|forward| forward.y), Ok(1.0));
    let world = game.world();
    world.request_model(ModelKey(1)).expect("there");
    world.suppress_single_player_state().expect("nothing to do");
}
