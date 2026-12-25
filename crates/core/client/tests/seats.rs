//! Entering and leaving vehicles, with the games of the players on a real server (networking.md §7.2,
//! §4 flows).

mod street;

use std::collections::BTreeMap;

use sixm_client_core::{SeatRefusal, SeatState};
use sixm_common::config::load_section;
use sixm_game_api::fake::Controls;
use sixm_game_api::{self as game_api, Game, Heading, Player as _, Vec3};
use sixm_proto::control::{DenyReason, Owner, Seat, TakebackReason};
use sixm_proto::{ControlMessage, MovementState};
use sixm_sync::{EntityState, seat_position, simulator};
use sixm_telemetry::position_log::{
    EntityError, EntityKind, PositionLogReader, SampleFlags, Thresholds, compare, read_position_log,
};
use street::{SEATS, Street, TICK_S, metres};

const ANA: usize = 0;
const BEN: usize = 1;
const CLEO: usize = 2;
/// How a log says that something sits nowhere.
const NO_SEAT: u8 = 255;

#[test]
fn driver_handover() {
    let mut street = Street::new(2, 2, SEATS);
    let car = street.car;
    assert!(street.players[ANA].said.1.is_none(), "only its ped");
    street.enter(ANA, Seat::Driver);
    let ana = &street.players[ANA];
    let bits = car.bits();
    let handle = ana.handle(car).expect("there");
    assert_eq!(ana.sits_in(), Some((handle, game_api::Seat::Driver)));
    assert!(
        ana.said.1.is_some(),
        "it uploads from the frame of the grant on"
    );

    // It simulates the car, and the server and the other follow.
    street.players[ANA].velocity = [0.0, 20.0];
    let mut updates = 0;
    for _ in 0..60 {
        street.tick();
        let ana = &street.players[ANA];
        assert_eq!(ana.stats.corrected_m, None);
        updates += u32::from(ana.stats.sent.is_some() && ana.said.1.is_some());
    }
    assert_eq!(updates, 60, "30 per second");
    let said = street.players[ANA].said.1.expect("the car");
    assert!((said.velocity[1] - 20.0).abs() < 0.3, "{:?}", said.velocity);
    let here = street.players[ANA].car_at(car);
    let behind = 20.0 * TICK_S * 2.0;
    assert!((here[1] - street.at(car)[1] - behind).abs() < 1.0);
    let shown = street.players[BEN].car_at(car);
    assert!(shown[1] > 30.0 && shown[1] < here[1], "{shown:?}");
    assert_eq!(street.rejects.get(), 0);

    // The server takes it back after three jumps.
    street.players[ANA].velocity = [0.0, 0.0];
    for _ in 0..3 {
        let ana = &street.players[ANA];
        let vehicle = ana.game.world().vehicle(handle).expect("live");
        let at = vehicle.position().expect("live");
        let away = Vec3 {
            x: at.x + 200.0,
            ..at
        };
        vehicle.set_position(away).expect("live");
        street.tick();
    }
    let revoked = ControlMessage::OwnershipRevoked {
        entity: bits,
        reason: TakebackReason::Teleport,
    };
    street.heard.clear();
    street.ticks(5);
    assert_eq!(street.heard, [(ANA, revoked)]);
    // Moved to where the server has it, and shown there from then on. The driver still sits in it.
    let server = street.at(car);
    for _ in 0..10 {
        let ana = &street.players[ANA];
        assert!(
            metres(ana.car_at(car), server) < 0.05,
            "{:?}",
            ana.car_at(car)
        );
        assert!(ana.is_seated(car, Seat::Driver));
        assert_eq!(ana.sits_in(), Some((handle, game_api::Seat::Driver)));
        assert_eq!(simulator(&street.world, car), None);
        street.tick();
    }
    // It agrees with the server, and gets the car back.
    street.heard.clear();
    street.ticks(70);
    let granted = ControlMessage::SeatGranted {
        vehicle: bits,
        seat: Seat::Driver,
        vehicle_owner: Owner::Client(0),
    };
    assert_eq!(street.heard, [(ANA, granted)]);
    street.players[ANA].velocity = [0.0, 10.0];
    street.ticks(30);
    assert!(street.at(car)[1] > server[1] + 5.0, "it drives again");
    assert!(metres(street.players[ANA].car_at(car), street.at(car)) < 2.0);
}

#[test]
fn passenger_attach() {
    let mut street = Street::new(3, 2, SEATS);
    let car = street.car;
    street.enter(ANA, Seat::Driver);
    street.ticks(10);
    street.enter(BEN, Seat::FrontRight);
    street.players[ANA].velocity = [15.0, 0.0];
    let owner = simulator(&street.world, car);
    let [ana, ben] = [ANA, BEN].map(|index| street.players[index].own());
    let mut told = None;
    for tick in 0..60 {
        street.tick();
        let player = &street.players[BEN];
        // Its movement and flags are news. For the rest it repeats what the server said.
        let (ped, vehicle) = player.said;
        let ped = ped.expect("its ped");
        assert_eq!(vehicle, None);
        assert_eq!(ped.movement, MovementState::InVehicle);
        let known = player.frame.own_ped().expect("a ped").known;
        assert!(metres(ped.position, known.position) < 0.02);
        assert_eq!(player.stats.corrected_m, None);
        if tick < 20 {
            continue;
        }
        // Its game carries it, in the car as it shows it.
        let at = player.game.state().expect("a player").position;
        assert_eq!([at.x, at.y, at.z], player.car_at(car));
        let handle = player.handle(car).expect("there");
        assert_eq!(player.sits_in(), Some((handle, game_api::Seat::FrontRight)));
        assert_eq!(player.sees_in(ana), Some((handle, game_api::Seat::Driver)));
        told = Some(handle);

        // The driver sees it beside them, and an observer sees both.
        let driver = &street.players[ANA];
        let there = driver.handle(car).expect("there");
        assert_eq!(
            driver.sees_in(ben),
            Some((there, game_api::Seat::FrontRight))
        );
        let observer = &street.players[CLEO];
        let there = observer.handle(car).expect("there");
        assert_eq!(observer.sees_in(ana), Some((there, game_api::Seat::Driver)));
        assert_eq!(
            observer.sees_in(ben),
            Some((there, game_api::Seat::FrontRight))
        );
    }
    assert!(told.is_some());
    assert!(street.at(car)[0] > 20.0);
    assert_eq!(simulator(&street.world, car), owner, "the driver keeps it");
    assert_eq!(street.rejects.get(), 0);
}

/// What a player reads who may not enter, and that it walks on.
#[test]
fn seat_denials() {
    let mut street = Street::new(3, 1, SEATS);
    let (car, far) = (street.car, street.park([30.0, 0.0, 0.0], 0));
    let elsewhere = street.park([0.0; 3], 1);
    street.ticks(10);
    let denied = |street: &mut Street, index: usize, vehicle, seat, reason| {
        street.players[index].frame.enter(vehicle, seat);
        assert_eq!(
            street.players[index].frame.seat(),
            SeatState::Asking { vehicle, seat }
        );
        street.ticks(5);
        let player = &mut street.players[index];
        assert_eq!(player.frame.seat(), SeatState::OnFoot);
        assert_eq!(
            player.frame.seat_refusal(),
            Some(SeatRefusal::Denied(reason))
        );
        assert_eq!(player.frame.seat_refusal(), None, "shown once");
        assert_eq!(player.sits_in(), None);
        assert_eq!(
            player.said.0.expect("its ped").movement,
            MovementState::Idle
        );
        // The server takes four requests per second.
        street.ticks(15);
    };
    denied(&mut street, ANA, far, Seat::Driver, DenyReason::TooFar);
    denied(
        &mut street,
        ANA,
        elsewhere,
        Seat::Driver,
        DenyReason::WrongBucket,
    );
    denied(
        &mut street,
        ANA,
        car,
        Seat::FrontRight,
        DenyReason::NoDriver,
    );

    // Two in one tick: the car is on its way to the first, and the second does not wait for it.
    street.players[ANA].frame.enter(car, Seat::Driver);
    denied(
        &mut street,
        BEN,
        car,
        Seat::FrontRight,
        DenyReason::Occupied,
    );
    denied(&mut street, CLEO, car, Seat::Driver, DenyReason::Occupied);
    street.enter(BEN, Seat::FrontRight);
    assert_eq!(street.rejects.get(), 0);
}

#[test]
fn seat_timeout() {
    let mut street = Street::new(1, 1, SEATS);
    street.hold_answers(ANA, 35);
    let car = street.car;
    street.players[ANA].frame.enter(car, Seat::Driver);
    let asking = SeatState::Asking {
        vehicle: car,
        seat: Seat::Driver,
    };
    for _ in 0..30 {
        assert_eq!(street.players[ANA].frame.seat(), asking);
        street.tick();
    }
    street.tick();
    let ana = &mut street.players[ANA].frame;
    assert_eq!(ana.seat(), SeatState::OnFoot, "the prompt is gone");
    assert_eq!(ana.seat_refusal(), Some(SeatRefusal::NoAnswer));

    // For the server it sits.
    street.ticks(10);
    let ana = &street.players[ANA];
    assert!(ana.is_seated(car, Seat::Driver));
    assert_eq!(ana.sits_in().map(|(it, _)| it), ana.handle(car));
    // The server heard nothing of the car for half a second, and took it back. It agrees with the
    // server where it stands, and may drive after the freeze.
    street.hold_answers(ANA, 0);
    street.ticks(100);
    assert!(street.players[ANA].is_seated(car, Seat::Driver));
    street.players[ANA].velocity = [0.0, 10.0];
    street.ticks(60);
    assert!(street.at(car)[1] > 10.0);
    assert_eq!(street.rejects.get(), 0);
}

/// The build data has where the seats are, and a client that shows a passenger finds it where the
/// server has it.
#[test]
fn seat_offsets() {
    let file = std::env::temp_dir().join(format!("sixm-seats-{}.toml", std::process::id()));
    let data = "[seats]\ndriver = [-0.41, 0.23, 0.31]\nfront_right = [0.41, 0.23, 0.31]\n\
                rear_left = [-0.39, -0.77, 0.34]\nrear_right = [0.39, -0.77, 0.34]\n";
    std::fs::write(&file, data).expect("a file");
    let seats: BTreeMap<String, [f32; 3]> = load_section(&file, "seats").expect("offsets");
    std::fs::remove_file(&file).expect("the file");
    let seats = ["driver", "front_right", "rear_left", "rear_right"].map(|name| seats[name]);

    let mut street = Street::new(3, 0, seats);
    let car = street.car;
    street.enter(ANA, Seat::Driver);
    street.ticks(5);
    street.enter(BEN, Seat::RearRight);
    for turn in 0..8 {
        let yaw = turn as f32 * std::f32::consts::FRAC_PI_4;
        let ana = &street.players[ANA];
        let handle = ana.handle(car).expect("there");
        let vehicle = ana.game.world().vehicle(handle).expect("live");
        vehicle
            .set_heading(game_api::Heading(yaw.to_degrees()))
            .expect("live");
        street.ticks(15);
        for (index, seat) in [(ANA, Seat::Driver), (BEN, Seat::RearRight)] {
            let ped = street.players[index].own();
            let EntityState::Ped(shown) = street.shown(CLEO, ped) else {
                panic!("a ped");
            };
            let off = metres(shown.position, street.at(ped));
            assert!(off < 0.01, "{seat:?} {off} m off at {yaw}");
            let server = seat_position(street.at(car), yaw, seats[seat as usize]);
            assert!(metres(server, street.at(ped)) < 0.01);
        }
    }
}

/// The logs the exit test compares, with a driver and a passenger in the car.
#[test]
fn the_position_logs_agree_on_a_drive() {
    let file = |name: &str| {
        let name = format!("sixm-seats-{}-{name}.plog", std::process::id());
        std::env::temp_dir().join(name)
    };
    let files = ["ana", "ben", "cleo"].map(file);
    let mut street = Street::new(3, 2, SEATS);
    let car = street.car;
    for (index, file) in files.iter().enumerate() {
        let (owner, observer) = if index == CLEO {
            (None, Some(file.as_path()))
        } else {
            (Some(file.as_path()), None)
        };
        let label = format!("player {index}");
        street.log(index, owner, observer, &label);
    }
    street.enter(ANA, Seat::Driver);
    street.ticks(5);
    street.enter(BEN, Seat::RearLeft);
    street.players[ANA].velocity = [20.0, 0.0];
    street.ticks(120);
    let peds = [ANA, BEN].map(|index| street.players[index].own().index());
    for player in street.players {
        let stats = player.frame.end().0.finish().expect("written");
        assert_eq!(stats.expect("a log").dropped, 0);
    }
    let [ana, ben, cleo] = files.map(|file| {
        let log = read_position_log(&file).expect("readable");
        std::fs::remove_file(&file).expect("the file");
        log
    });
    let seat = |log: &PositionLogReader, entity: u32| {
        let last = log.samples().filter(|sample| sample.entity_index == entity);
        last.last().map(|sample| sample.seat)
    };
    assert_eq!(seat(&ana, peds[ANA]), Some(Seat::Driver as u8));
    assert_eq!(seat(&cleo, peds[ANA]), Some(Seat::Driver as u8));
    assert_eq!(seat(&cleo, peds[BEN]), Some(Seat::RearLeft as u8));
    assert_eq!(seat(&cleo, car.index()), Some(NO_SEAT));
    let rides = |log: &PositionLogReader| {
        let mut samples = log.samples();
        samples.any(|sample| sample.flags.contains(SampleFlags::IN_VEHICLE))
    };
    assert!(
        rides(&ana) && !rides(&ben),
        "the driver knows where they are"
    );

    let compared = compare(&ana, &[cleo], Thresholds::default()).expect("one session");
    assert!(compared.violations.is_empty(), "{:?}", compared.violations);
    let ridden = |kind: &&EntityError| kind.kind == EntityKind::Vehicle;
    let error = compared.per_entity.iter().find(ridden).expect("the car");
    // The car and its driver.
    assert!(error.matched > 150, "{}", error.matched);
    assert!(error.max < 0.5, "{} m", error.max);
}

/// Out beside the car, which the server believes, and in again. Nobody stays behind in a seat.
#[test]
fn in_and_out_and_changing_seats() {
    let mut street = Street::new(2, 2, SEATS);
    let car = street.car;
    let [ana, ben] = [ANA, BEN].map(|index| street.players[index].own());
    for round in 0..6 {
        street.enter(ANA, Seat::Driver);
        street.ticks(15);
        street.enter(BEN, Seat::FrontRight);
        street.players[ANA].velocity = [0.0, 8.0];
        street.ticks(20);
        street.players[ANA].velocity = [0.0; 2];
        street.ticks(10);
        street.players[ANA].frame.leave();
        street.ticks(15);
        assert_eq!(street.players[ANA].sits_in(), None, "round {round}");
        assert_eq!(street.world.attached_to(ana), None);
        assert_eq!(simulator(&street.world, car), None, "parked");
        let out = metres(street.at(ana), street.at(car));
        assert!(out > 1.0 && out < 2.0, "{out} m from the car");
        let handle = street.players[BEN].handle(ana).expect("visible");
        let seen = street.players[BEN].game.world().ped(handle).expect("live");
        assert_eq!(seen.vehicle().expect("live"), None);

        // The passenger moves over, and drives on.
        street.enter(BEN, Seat::Driver);
        street.players[BEN].velocity = [0.0, 8.0];
        let before = street.at(car)[1];
        street.ticks(20);
        assert!(street.at(car)[1] > before + 2.0);
        street.players[BEN].velocity = [0.0; 2];
        street.ticks(10);
        street.players[BEN].frame.leave();
        street.ticks(15);
        assert_eq!(street.world.attached_to(ben), None);
        // Back to the car for the next round.
        let at = street.at(car);
        for player in &street.players {
            assert!(player.stats.corrected_m.is_none());
        }
        assert!(metres(street.at(ana), at) < 9.0);
        let walk = |street: &mut Street| {
            let ana = street.players[ANA].game.state().expect("a player").position;
            let ped = street.players[ANA].game.player().and_then(|it| it.ped());
            let ped = ped.expect("a ped");
            let ped = street.players[ANA].game.world().ped(ped).expect("live");
            let left = at[1] - ana.y;
            let y = ana.y + left.clamp(-0.08, 0.08);
            ped.set_position(Vec3 { y, ..ana }).expect("live");
            left.abs() > 0.1
        };
        while walk(&mut street) {
            street.tick();
        }
        street.ticks(10);
    }
    assert_eq!(street.rejects.get(), 0);
}

/// What it moved meanwhile was too fast for one tick, and the server pulled it back.
#[test]
fn a_game_that_stutters_is_not_pulled_back() {
    for stuck in 1..=8 {
        let mut street = Street::new(1, 2, SEATS);
        let ana = &street.players[ANA];
        ana.game.steer(Controls {
            move_axis: [0.0, 1.0],
            heading: Heading(0.0),
        });
        let (own, from) = (ana.own(), street.at(ana.own()));
        for _ in 0..12 {
            street.players[ANA].is_stuck = true;
            street.ticks(stuck);
            street.players[ANA].is_stuck = false;
            street.ticks(2);
            let corrected = street.players[ANA].stats.corrected_m;
            assert_eq!(corrected, None, "{stuck} ticks");
        }
        assert_eq!(street.rejects.get(), 0, "{stuck} ticks");
        assert!(metres(street.at(own), from) > 7.0, "it ran");
    }
}

/// The player uses the controls of the game, which asks nobody.
#[test]
fn the_game_lets_the_player_in_and_out() {
    let mut street = Street::new(2, 2, SEATS);
    let car = street.car;
    let put = |street: &Street, index: usize| {
        let player = &street.players[index];
        let ped = player.game.player().and_then(|it| it.ped());
        let ped = player.game.world().ped(ped.expect("a ped")).expect("live");
        let car = player.handle(car).expect("there");
        ped.put_in_vehicle(car, game_api::Seat::Driver)
            .expect("free");
    };
    put(&street, ANA);
    street.ticks(8);
    assert!(street.players[ANA].is_seated(car, Seat::Driver));

    // The second does not see the driver in time. It is put out again.
    let ana = street.players[ANA].own();
    let handle = street.players[BEN].handle(ana).expect("visible");
    let driver = street.players[BEN].game.world().ped(handle).expect("live");
    let beside = Vec3 {
        x: 5.0,
        ..Vec3::default()
    };
    driver.set_position(beside).expect("live");
    put(&street, BEN);
    street.ticks(8);
    let ben = &mut street.players[BEN];
    assert_eq!(
        ben.frame.seat_refusal(),
        Some(SeatRefusal::Denied(DenyReason::Occupied))
    );
    assert_eq!((ben.frame.seat(), ben.sits_in()), (SeatState::OnFoot, None));

    let player = &street.players[ANA];
    let ped = player.game.player().and_then(|it| it.ped());
    let ped = player.game.world().ped(ped.expect("a ped")).expect("live");
    ped.set_position(Vec3 {
        x: -1.2,
        ..Vec3::default()
    })
    .expect("live");
    street.ticks(8);
    assert_eq!(street.players[ANA].frame.seat(), SeatState::OnFoot);
    assert_eq!(street.world.attached_to(ana), None);
    assert!((street.at(ana)[0] + 1.2).abs() < 0.02);
    assert_eq!(street.rejects.get(), 0);
}

/// The car leaves the world with a player in it.
#[test]
fn a_vehicle_that_goes_leaves_its_driver() {
    let mut street = Street::new(1, 1, SEATS);
    let car = street.car;
    street.enter(ANA, Seat::Driver);
    street.ticks(5);
    assert!(street.world.despawn(car));
    street.ticks(15);
    let ana = &street.players[ANA];
    assert_eq!(ana.frame.seat(), SeatState::OnFoot);
    assert_eq!(ana.sits_in(), None);
    assert_eq!(ana.said.0.expect("its ped").movement, MovementState::Idle);
}
