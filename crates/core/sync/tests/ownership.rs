//! Ownership and seats against the rules of networking.md §7.

mod town;

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::ControlMessage;
use sixm_proto::control::{DenyReason, Owner as WireOwner, Seat, TakebackReason};
use sixm_sync::{Notice, OwnershipConfig, OwnershipTable, simulator, spawn_ped};
use sixm_world::{Owner, Ownership, World};
use town::{ANA, BEN, CLEO, SEATS, Town, at};

fn granted(client: ClientId, vehicle: EntityId, seat: Seat, owner: ClientId) -> Notice {
    Notice {
        client,
        message: ControlMessage::SeatGranted {
            vehicle: vehicle.bits(),
            seat,
            vehicle_owner: WireOwner::Client(owner.0),
        },
    }
}

fn denied(client: ClientId, vehicle: EntityId, seat: Seat, reason: DenyReason) -> Notice {
    Notice {
        client,
        message: ControlMessage::SeatDenied {
            vehicle: vehicle.bits(),
            seat,
            reason,
        },
    }
}

fn revoked(client: ClientId, entity: EntityId, reason: TakebackReason) -> Notice {
    Notice {
        client,
        message: ControlMessage::OwnershipRevoked {
            entity: entity.bits(),
            reason,
        },
    }
}

/// Two clients want one seat in the same tick: one gets it, the same one in either order.
#[test]
fn claim_race() {
    let race = |order: [ClientId; 2]| {
        let mut town = Town::new();
        for client in order {
            town.request(client, Seat::Driver);
        }
        assert!(town.notices.is_empty(), "answered by the tick, all at once");
        town.tick();
        (town.notices, town.car)
    };
    let (notices, car) = race([ANA, BEN]);
    let expected = [
        granted(ANA, car, Seat::Driver, ANA),
        denied(BEN, car, Seat::Driver, DenyReason::Occupied),
    ];
    assert_eq!(notices, expected);
    assert_eq!(race([BEN, ANA]).0, expected);

    // A client cannot take two seats in one tick either.
    let mut town = Town::new();
    town.request(ANA, Seat::Driver);
    town.request(ANA, Seat::FrontRight);
    let expected = [denied(ANA, car, Seat::FrontRight, DenyReason::Occupied)];
    assert_eq!(town.notices, expected);
}

#[test]
fn driver_grant() {
    let ask = |prepare: &dyn Fn(&mut Town)| {
        let mut town = Town::new();
        prepare(&mut town);
        town.notices.clear();
        town.request(ANA, Seat::Driver);
        town.tick();
        let answer = town.notices.pop().expect("an answer").message;
        match answer {
            ControlMessage::SeatGranted { .. } => None,
            ControlMessage::SeatDenied { reason, .. } => Some(reason),
            other => panic!("{other:?}"),
        }
    };
    let set = |state: Ownership| {
        move |town: &mut Town| {
            let car = town.car;
            town.world
                .set_ownership(car, Owner::Server, state)
                .expect("the car");
        }
    };
    assert_eq!(ask(&|_| {}), None, "held by the server");
    assert_eq!(ask(&set(Ownership::Free)), None);
    let frozen = |wronged| Ownership::Frozen {
        until: Tick(99),
        wronged,
    };
    assert_eq!(ask(&set(frozen(false))), None, "its owner went silent");
    assert_eq!(ask(&set(frozen(true))), Some(DenyReason::Occupied));
    // Denied, not queued: nothing is left to grant once the transfer is over.
    let transfer = Ownership::Transferring {
        to: CLEO,
        tick: Tick(0),
    };
    assert_eq!(ask(&set(transfer)), Some(DenyReason::Occupied));

    // The nearest door is 1 m from the origin of the car, so 4 m from here is 3 m from it.
    let stand = |x: f32| move |town: &mut Town| town.place(ANA, [x, 0.0, 0.0]);
    assert_eq!(ask(&stand(-3.99)), None);
    assert_eq!(ask(&stand(-4.01)), Some(DenyReason::TooFar));
    let gone = |town: &mut Town| {
        town.world.despawn(town.car);
    };
    assert_eq!(ask(&gone), Some(DenyReason::TooFar));
    let elsewhere = |town: &mut Town| town.car = town.car_in_bucket(7);
    assert_eq!(ask(&elsewhere), Some(DenyReason::WrongBucket));
    let taken = |town: &mut Town| town.drive(BEN);
    assert_eq!(ask(&taken), Some(DenyReason::Occupied));
    let passenger = |town: &mut Town| {
        town.drive(BEN);
        town.request(ANA, Seat::FrontRight);
        town.tick();
    };
    assert_eq!(ask(&passenger), Some(DenyReason::Occupied), "leave first");

    let mut town = Town::new();
    town.request(ANA, Seat::FrontRight);
    town.tick();
    let alone = denied(ANA, town.car, Seat::FrontRight, DenyReason::NoDriver);
    assert_eq!(town.notices, [alone]);
}

#[test]
fn the_first_update_completes_a_transfer() {
    let mut town = Town::new();
    town.request(ANA, Seat::Driver);
    town.tick();
    let transferring = matches!(
        town.world.ownership(town.car),
        Some(Ownership::Transferring { to: ANA, .. })
    );
    assert!(transferring);
    assert!(!town.update(BEN, town.car, [0.0; 3]));
    assert!(
        town.update(ANA, town.car, [0.0; 3]),
        "the new owner's count"
    );
    assert_eq!(town.world.owner(town.car), Some(Owner::Client(ANA)));
    assert_eq!(town.world.ownership(town.car), Some(Ownership::Held));
}

#[test]
fn passenger_keeps_owner() {
    let mut town = Town::new();
    town.drive(ANA);
    town.notices.clear();
    town.request(BEN, Seat::FrontRight);
    town.tick();
    let car = town.car;
    assert_eq!(town.notices, [granted(BEN, car, Seat::FrontRight, ANA)]);
    assert_eq!(simulator(&town.world, car), Some(ANA));
    let ben = town.ped(BEN);
    assert_eq!(town.world.attached_to(ben), Some(car));
    assert_eq!(town.world.seat(ben), Some(sixm_world::Seat::FrontRight));

    // It rides along, on its seat: 1 m to the right of a car that now faces the other way.
    town.turn_car([100.0, 0.0, 0.0], std::f32::consts::PI);
    town.tick();
    let seat = town.world.position(ben).expect("live");
    let expected = [100.0 - SEATS[1][0], -SEATS[1][1], 0.0];
    assert!(
        seat.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3),
        "{seat:?}"
    );

    // Only the seat it is in can be left.
    let table = &mut town.table;
    table.release_seat(&mut town.world, BEN, car, Seat::Driver);
    assert_eq!(town.world.attached_to(ben), Some(car));
    table.release_seat(&mut town.world, BEN, car, Seat::FrontRight);
    assert_eq!(town.world.attached_to(ben), None);
    assert_eq!(simulator(&town.world, car), Some(ANA));
    table.release_seat(&mut town.world, ANA, car, Seat::Driver);
    assert_eq!(town.world.ownership(car), Some(Ownership::Free));
    assert_eq!(town.world.velocity(car), Some([0.0; 3]), "parked");
}

#[test]
fn silence_and_freeze() {
    let mut town = Town::new();
    let ana = town.ped(ANA);
    town.ticks(14, &[BEN, CLEO]);
    assert_eq!(simulator(&town.world, ana), Some(ANA));
    town.ticks(1, &[BEN, CLEO]);
    let until = Tick(15 + 60);
    let frozen = Ownership::Frozen {
        until,
        wronged: false,
    };
    assert_eq!(town.world.ownership(ana), Some(frozen));

    town.ticks(59, &[BEN, CLEO]);
    assert_eq!(town.world.ownership(ana), Some(frozen));
    town.ticks(1, &[BEN, CLEO]);
    assert_eq!(town.now, until);
    assert_eq!(town.world.ownership(ana), Some(Ownership::Held));
    assert_eq!(town.world.owner(ana), Some(Owner::Server));
    town.ticks(100, &[BEN, CLEO]);
    // Told once, and nobody else was.
    assert_eq!(town.notices, [revoked(ANA, ana, TakebackReason::Silent)]);
}

/// A lost grant: the new driver never moves the car, so the next player can have it.
#[test]
fn a_silent_driver_loses_car_and_seat() {
    let mut town = Town::new();
    town.request(ANA, Seat::Driver);
    town.tick();
    town.ticks(15, &[BEN, CLEO]);
    town.notices.clear();
    town.request(BEN, Seat::Driver);
    town.tick();
    let car = town.car;
    assert_eq!(town.notices, [granted(BEN, car, Seat::Driver, BEN)]);
    assert_eq!(town.world.attached_to(town.ped(ANA)), None);
}

#[test]
fn a_taken_back_entity_returns_after_three_agreeing_updates() {
    let mut town = Town::new();
    let ana = town.ped(ANA);
    let stood = town.world.position(ana).expect("live");
    let away = [stood[0] + 2.1, stood[1], stood[2]];
    town.freeze(ana, TakebackReason::Teleport);
    town.freeze(ana, TakebackReason::Teleport);
    assert_eq!(
        town.notices,
        [revoked(ANA, ana, TakebackReason::Teleport)],
        "told once"
    );

    // Two that agree, one that does not, two again: never three in a row.
    for position in [stood, stood, away, stood, stood] {
        assert!(!town.update(ANA, ana, position), "not the owner any more");
    }
    town.ticks(60, &[BEN, CLEO]);
    assert_eq!(simulator(&town.world, ana), None);
    // Those of another client do not count.
    town.update(BEN, ana, stood);
    town.tick();
    assert_eq!(simulator(&town.world, ana), None);
    town.update(ANA, ana, stood);
    town.tick();
    assert_eq!(simulator(&town.world, ana), Some(ANA));
    assert!(town.update(ANA, ana, away));

    // The second violation is the last.
    town.freeze(ana, TakebackReason::Speed);
    for _ in 0..200 {
        town.update(ANA, ana, away);
        town.ticks(1, &[BEN, CLEO]);
    }
    assert_eq!(simulator(&town.world, ana), None);
}

#[test]
fn disconnect_rejoin() {
    let mut town = Town::new();
    town.drive(ANA);
    town.request(BEN, Seat::FrontRight);
    town.tick();
    town.request(ANA, Seat::RearLeft);
    town.turn_car([50.0, 0.0, 0.0], 0.0);
    town.tick();
    town.notices.clear();

    let (ana, car) = (town.ped(ANA), town.car);
    let record = town.players[0];
    let gone = town.table.disconnect(&mut town.world, record, town.now);
    assert_eq!(gone, Some(ana), "to announce to the observers");
    assert!(!town.world.is_live(ana));
    let frozen = matches!(
        town.world.ownership(car),
        Some(Ownership::Frozen { wronged: false, .. })
    );
    assert!(frozen);
    assert_eq!(town.world.owner(car), Some(Owner::Server));
    assert_eq!(town.world.attached_to(town.ped(BEN)), None, "all get out");

    // Within 30 s, as another client of another session, where the ped was.
    let left = town.now;
    let (client, session) = (ClientId(9), SessionId(90));
    let again = |table: &mut OwnershipTable, after: u32| {
        table.rejoin(record.session, client, session, left + after)
    };
    let mut table = OwnershipTable::new(OwnershipConfig::default());
    table.disconnect(&mut World::new(), record, left);
    assert_eq!(again(&mut table, 900), None, "too late");
    let mut back = again(&mut town.table, 899).expect("in time");
    assert_eq!((back.client, back.session), (client, session));
    let expected = [50.0 + SEATS[0][0], SEATS[0][1], 0.0];
    assert_eq!(back.last_position, expected);
    assert_eq!(again(&mut town.table, 899), None, "once");

    let ped = spawn_ped(&mut town.world, &mut back, 1).expect("room");
    assert_eq!(town.world.position(ped), Some(expected));
    assert_eq!(simulator(&town.world, ped), Some(client));
    assert_eq!(town.world.player(ped), Some(client));
    assert_ne!(ped, ana);
}

/// The snapshots of the offender are lost. It learns of the take-back all the same, once: the
/// notice is no part of them.
#[test]
fn a_revocation_does_not_depend_on_datagrams() {
    let mut town = Town::new();
    let ana = town.ped(ANA);
    let mut control = Vec::new();
    town.freeze(ana, TakebackReason::Speed);
    for _ in 0..100 {
        town.ticks(1, &[BEN, CLEO]);
        town.snapshot_to_nowhere();
        control.append(&mut town.notices);
    }
    assert_eq!(control, [revoked(ANA, ana, TakebackReason::Speed)]);
}

#[test]
fn a_reused_slot_inherits_nothing() {
    let mut town = Town::new();
    let ana = town.ped(ANA);
    town.freeze(ana, TakebackReason::Speed);
    town.freeze(ana, TakebackReason::Speed);
    town.world.despawn(ana);
    let ped = spawn_ped(&mut town.world, &mut town.players[0], 1).expect("room");
    assert_eq!(ped.index(), ana.index());
    town.freeze(ped, TakebackReason::Speed);
    let stood = at(ANA);
    for _ in 0..3 {
        town.update(ANA, ped, stood);
    }
    town.ticks(61, &[BEN, CLEO]);
    assert_eq!(simulator(&town.world, ped), Some(ANA), "a first violation");
}
