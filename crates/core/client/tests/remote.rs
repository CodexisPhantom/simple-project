//! Where a client shows the entities of other players (networking.md §9).

mod scene;

use std::sync::Arc;

use scene::{NOWHERE, Scene, TICK_US, car, ped, welcome};
use sixm_client_core::{Change, ClientFrame, FrameMoves, Held, queues};
use sixm_common::Tick;
use sixm_game_api::Game;
use sixm_proto::control::{EntityKind, Seat};
use sixm_proto::{ControlMessage, Occupancy, PedFlags, PedState, VehicleState};
use sixm_sync::EntityState;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, MonotonicUs};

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

/// What did not change is not written in every frame, and what the game moved comes back.
#[test]
fn what_stands_still_is_written_only_in_its_turn() {
    let mut scene = Scene::new();
    let stander = scene.announce(1, EntityKind::Ped);
    let walker = scene.announce(2, EntityKind::Ped);
    let mut x = 0.0;
    let mut tick = |scene: &mut Scene| {
        x += 1.0;
        scene.tick(&[(stander, ped(1.0)), (walker, ped(x))], &[])
    };
    for _ in 0..8 {
        tick(&mut scene);
    }
    let (mut calls, mut moved) = (0, 0);
    for _ in 0..16 {
        let moves = tick(&mut scene);
        calls += moves.calls;
        moved += moves.moved;
    }
    // 16 lookups each, and two turns each, which write the position and the heading. Between
    // them only the walker is written, and only where it is: it keeps its heading.
    assert_eq!((calls, moved), ((16 + 2 * 2) + (16 + 16 + 2), 2 + 16));

    let there = scene.there(stander).expect("visible");
    let ped_there = scene.world().ped(there).expect("live");
    ped_there.set_position(NOWHERE).expect("live");
    for _ in 0..8 {
        tick(&mut scene);
    }
    assert_eq!(scene.place(there).0.x, 1.0);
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
fn an_entity_the_game_removed_comes_back_and_waits_longer_if_that_goes_on() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Ped);
    scene.tick(&[(entity, ped(1.0))], &[]);
    scene.tick(&[(entity, ped(1.0))], &[]);
    // Ticks until it is in the game again, after the game took it away.
    let mut lose = || {
        let there = scene.there(entity).expect("visible");
        scene.changes();
        scene.world().delete(there).expect("live");
        let moves = scene.tick(&[(entity, ped(1.0))], &[]);
        assert_eq!((moves.shown, moves.moved, moves.refused), (1, 0, 1));
        assert_eq!(scene.changes(), [Change::Vanished(entity)]);
        let mut ticks = 0;
        while scene.there(entity).is_none() {
            ticks += 1;
            assert!(ticks < 200, "it does not come back");
            scene.tick(&[(entity, ped(1.0))], &[]);
        }
        assert_ne!(scene.there(entity), Some(there));
        ticks
    };
    assert!(lose() <= 3);
    let second = lose();
    assert!((30..=34).contains(&second), "{second} ticks, a second");
    let third = lose();
    assert!((60..=64).contains(&third), "{third} ticks, two seconds");
}

/// A ped in a seat is not moved, so its loss shows when it is put into its vehicle again.
#[test]
fn a_vehicle_and_who_sits_in_it_come_back() {
    let mut scene = Scene::new();
    let rider = scene.announce(1, EntityKind::Ped);
    let taxi = scene.announce(2, EntityKind::Vehicle);
    let seat = scene.handles.lookup(rider).expect("announced");
    let driven = VehicleState {
        occupancy: Occupancy::EMPTY.with(Seat::Driver, seat),
        ..car(5.0)
    };
    let seated = PedState {
        flags: PedFlags::ATTACHED,
        ..ped(5.0)
    };
    let run = |scene: &mut Scene| {
        for _ in 0..8 {
            scene.tick(&[(rider, seated)], &[(taxi, driven)]);
        }
        let ped = scene.there(rider).expect("the rider");
        let car = scene.there(taxi).expect("the taxi");
        let ped_in = scene.world().ped(ped).and_then(|ped| ped.vehicle());
        assert_eq!(ped_in, Ok(Some(car)));
        (ped, car)
    };
    let (ped_before, car_before) = run(&mut scene);
    scene.world().delete(ped_before).expect("live");
    scene.world().delete(car_before).expect("live");
    let (ped_after, car_after) = run(&mut scene);
    assert_ne!((ped_after, car_after), (ped_before, car_before));
    assert_eq!(scene.game.entity_count(), 3);
}

#[test]
fn the_end_of_a_session_leaves_nothing_of_it_in_the_game() {
    let mut scene = Scene::new();
    let peds: Vec<_> = (1..=40)
        .map(|index| scene.announce(index, EntityKind::Ped))
        .collect();
    let states: Vec<_> = peds.iter().map(|&entity| (entity, ped(1.0))).collect();
    for _ in 0..30 {
        scene.tick(&states, &[]);
    }
    assert_eq!(scene.game.entity_count(), 41);
    // The game removed one by itself, one is about to leave, and one is on its way.
    let gone = scene.there(peds[0]).expect("visible");
    scene.world().delete(gone).expect("live");
    scene.exit(peds[1]);
    let late = scene.announce(41, EntityKind::Ped);
    scene.tick(&[(late, ped(2.0))], &[]);
    assert_eq!(scene.there(late), None);

    let Scene { session, game, .. } = scene;
    let mut cleanup = session.end();
    let mut frames = 1;
    let mut before = game.entity_count();
    while !cleanup.step(game.world()) {
        assert!(before - game.entity_count() <= 32, "too much in one frame");
        before = game.entity_count();
        game.advance();
        frames += 1;
        assert!(frames < 10, "it does not end");
    }
    assert!(frames > 1);
    game.advance();
    // The ped of the player stays.
    assert_eq!(game.entity_count(), 1);
}

#[test]
fn a_snapshot_in_parts_is_one_arrival_for_the_jitter() {
    let mut scene = Scene::new();
    let peds: Vec<_> = (1..=3)
        .map(|index| scene.announce(index, EntityKind::Ped))
        .collect();
    let mut arrivals = Vec::new();
    for tick in 1..=150_u32 {
        for (part, &entity) in (0_i64..).zip(&peds) {
            // Each part follows the one before it after 20 ms, so the last one arrives after the
            // first of the next snapshot.
            let at = i64::from(tick) * TICK_US + part * 20_000;
            // Some parts do not arrive, now and then the first one too.
            if (part == 0 && tick % 30 == 0) || (part == 2 && tick % 7 == 0) {
                continue;
            }
            let datagram = scene.snapshot(tick, &[(entity, ped(1.0))], &[]);
            // Some arrive twice.
            if tick % 5 == 0 {
                arrivals.push((at + 30_000, datagram.clone()));
            }
            arrivals.push((at, datagram));
        }
    }
    arrivals.sort_by_key(|&(at, _)| at);
    for (at, datagram) in arrivals {
        let at = MonotonicUs(at);
        scene.session.receive(&datagram, at).expect("readable");
        scene.session.show(None, at);
    }
    // Nothing was late, so the delay is the least there is.
    let delay = scene.session.delay_ms();
    assert!((delay - 100.0).abs() < 0.1, "{delay} ms");
}

#[test]
fn the_nearest_appear_first() {
    let mut scene = Scene::new();
    let own = scene.announce(100, EntityKind::Ped);
    // How far each stands from the player, in the order they were announced.
    let metres = [70, 10, 120, 40, 90, 20, 60, 110, 30, 100, 50, 80_u8];
    let peds: Vec<_> = (1..)
        .zip(metres)
        .map(|(index, _)| scene.announce(index, EntityKind::Ped))
        .collect();
    let states: Vec<_> = peds
        .iter()
        .zip(metres)
        .map(|(&entity, x)| (entity, ped(f32::from(x))))
        .collect();
    let mut appeared = Vec::new();
    for _ in 0..12 {
        scene.receive(&states, &[]);
        scene.echo(own, &EntityState::Ped(ped(0.0)));
        scene.game.advance();
        let now = scene.clock.monotonic_us();
        scene.session.show(Some(scene.game.world()), now);
        let mut together: Vec<_> = scene
            .changes()
            .into_iter()
            .filter_map(|change| match change {
                Change::Appeared { entity, .. } => peds.iter().position(|&it| it == entity),
                Change::Vanished(_) => None,
            })
            .map(|index| metres[index])
            .collect();
        together.sort_unstable();
        if !together.is_empty() {
            appeared.push(together);
        }
    }
    let expected = [[10, 20, 30, 40], [50, 60, 70, 80], [90, 100, 110, 120]];
    assert_eq!(appeared, expected);
}

#[test]
fn a_flood_of_messages_takes_several_frames_and_datagrams_wait_for_it() {
    let mut scene = Scene::new();
    let (mut net, mut link) = queues(Registry::new().counter("dropped").expect("new registry"));
    let clock = Arc::clone(&scene.clock);
    let mut frame = ClientFrame::new(&welcome(), Arc::clone(&clock) as _, clock);
    let entities: Vec<_> = (1..=600)
        .map(|index| scene.announce(index, EntityKind::Ped))
        .collect();
    for &entity in &entities {
        let message = ControlMessage::EntitySpawned {
            entity: entity.bits(),
            kind: EntityKind::Ped,
            model: 1,
        };
        assert!(net.message(MonotonicUs(0), message));
    }
    let last = *entities.last().expect("some");
    let datagram = scene.snapshot(1, &[(last, ped(1.0))], &[]);
    assert!(net.datagram(MonotonicUs(0), &datagram));

    let mut advance = || {
        let stats = frame.advance(None, &Held::default(), &mut link);
        let replica = frame.session().replica();
        let is_known = |it: &&_| replica.get(**it).is_some();
        let known = entities.iter().filter(is_known).count();
        (known, stats.datagrams, stats.unreadable)
    };
    assert_eq!(advance(), (256, 0, 0));
    assert_eq!(advance(), (512, 0, 0));
    assert_eq!(advance(), (600, 1, 0));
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
