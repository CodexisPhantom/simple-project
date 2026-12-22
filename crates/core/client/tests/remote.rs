//! Where a client shows the entities of other players (networking.md §9).

mod scene;

use scene::{NOWHERE, Scene, car, ped};
use sixm_client_core::FrameMoves;
use sixm_common::Tick;
use sixm_game_api::Game;
use sixm_proto::control::EntityKind;
use sixm_proto::{PedFlags, PedState, VehicleState};
use sixm_sync::EntityState;
use sixm_telemetry::Clock;

/// The delay is three ticks: what the game shows is where the others were then.
#[test]
fn peds_and_vehicles_move_where_the_server_had_them() {
    let mut scene = Scene::new();
    let walker = scene.announce(1, EntityKind::Ped);
    let taxi = scene.announce(2, EntityKind::Vehicle);
    let mut last = FrameMoves::default();
    for tick in 1..=20 {
        let x = tick as f32;
        let driving = VehicleState {
            velocity: [-60.0, 0.0, 0.0],
            ..car(-2.0 * x)
        };
        last = scene.tick(&[(walker, ped(x))], &[(taxi, driving)]);
    }
    assert_eq!((last.shown, last.moved), (2, 2));
    assert_eq!((last.stalled, last.refused), (0, 0));
    assert!(last.depth >= Some(3), "{last:?}");
    let (position, heading) = scene.place(scene.there(walker).expect("visible"));
    assert!((position.x - 17.0).abs() < 0.05, "{position:?}");
    assert!((position.y - 5.0).abs() < 0.05, "{position:?}");
    assert!((heading - 90.0).abs() < 0.5, "{heading}");
    let (position, heading) = scene.place(scene.there(taxi).expect("visible"));
    assert!((position.x + 34.0).abs() < 0.05, "{position:?}");
    assert!((heading - 180.0).abs() < 0.5, "{heading}");
    // The position log needs what was shown, and for which tick.
    let shown: Vec<_> = scene.session.remote().shown().collect();
    assert_eq!(shown.len(), 2);
    for (_, shown) in shown {
        let ticks = shown.at.since(Tick(17));
        assert!(ticks.abs() < 0.05, "{ticks} ticks off");
    }
}

#[test]
fn a_ped_in_a_vehicle_is_not_moved() {
    let mut scene = Scene::new();
    let rider = scene.announce(1, EntityKind::Ped);
    scene.tick(&[(rider, ped(9.0))], &[]);
    scene.tick(&[(rider, ped(9.0))], &[]);
    let there = scene.there(rider).expect("visible");
    scene
        .world()
        .ped(there)
        .and_then(|ped| ped.set_position(NOWHERE))
        .expect("live");
    let seated = PedState {
        flags: PedFlags::ATTACHED,
        ..ped(9.0)
    };
    let mut moves = FrameMoves::default();
    for _ in 0..5 {
        moves = scene.tick(&[(rider, seated)], &[]);
        scene
            .world()
            .ped(there)
            .and_then(|ped| ped.set_position(NOWHERE))
            .expect("live");
    }
    assert_eq!((moves.shown, moves.moved), (1, 0));
}

#[test]
fn an_entity_the_game_lost_is_followed_and_not_moved() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Ped);
    let moves = scene.tick(&[(entity, ped(1.0))], &[]);
    assert_eq!((moves.shown, moves.moved, moves.refused), (1, 0, 0));
    assert_eq!(scene.tick(&[(entity, ped(1.0))], &[]).moved, 1);

    let there = scene.there(entity).expect("visible");
    scene.world().delete(there).expect("live");
    let moves = scene.tick(&[(entity, ped(1.0))], &[]);
    assert_eq!((moves.shown, moves.moved, moves.refused), (1, 0, 1));
}

/// What comes back in an echo is simulated here: showing it 100 ms in the past would pull it back.
#[test]
fn an_entity_simulated_here_is_left_alone() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Vehicle);
    scene.tick(&[], &[(entity, car(50.0))]);
    assert_eq!(scene.tick(&[], &[(entity, car(50.0))]).moved, 1);

    let there = scene.there(entity).expect("visible");
    scene.echo(entity, &EntityState::Vehicle(car(50.0)));
    let vehicle = scene.world().vehicle(there).expect("live");
    vehicle.set_position(NOWHERE).expect("live");
    let now = scene.clock.monotonic_us();
    let moves = scene.session.show(Some(scene.game.world()), now);
    assert_eq!(moves, FrameMoves::default());
    assert_eq!(scene.place(there).0, NOWHERE);
}
