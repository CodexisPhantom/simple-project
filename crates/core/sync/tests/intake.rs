//! Replays, wrong directions and spam, and what they cost a session.

use sixm_common::{ClientId, Tick};
use sixm_proto::ControlMessage;
use sixm_proto::control::{DenyReason, EntityKind, Owner, Seat, TakebackReason};
use sixm_proto::update::{AckWindow, InputFrame, StateUpdateHeader};
use sixm_sync::{Intake, Limits, RejectReason, Screened, Validator, Verdict};
use sixm_telemetry::metrics::{Counter, Registry, names};

const NOW: Tick = Tick(1_000);
const CLIENT: ClientId = ClientId(3);

fn intake() -> Intake {
    Intake::new(&Limits::default(), NOW)
}

fn validator() -> (Validator, Counter) {
    let rejects = Registry::new()
        .counter(names::SERVER_VALIDATION_REJECTS_TOTAL)
        .expect("new registry");
    (Validator::new(Limits::default(), rejects), rejects)
}

fn update(tick: u32, input: u32) -> StateUpdateHeader {
    StateUpdateHeader {
        tick: Tick(tick),
        ack: AckWindow::default(),
        input: InputFrame {
            move_axis: [0.0; 2],
            camera: [0.0; 2],
            buttons: 0,
            tick: Tick(input),
        },
    }
}

fn seat_request() -> ControlMessage {
    ControlMessage::SeatRequest {
        vehicle: 1,
        seat: Seat::Driver,
    }
}

#[test]
fn replay_and_future() {
    let mut intake = intake();
    assert_eq!(intake.state_update(&update(999, 50), NOW), Screened::Pass);
    assert_eq!(intake.state_update(&update(1000, 51), NOW), Screened::Pass);
    // The same one again, and one that was overtaken on the way: neither is an offence.
    for replayed in [update(1000, 51), update(999, 50), update(500, 60)] {
        assert_eq!(intake.state_update(&replayed, NOW), Screened::Drop);
    }

    // One second ahead is allowed, one tick more is not, and it does not move the limit.
    let future = Screened::Refuse(RejectReason::Future);
    assert_eq!(intake.state_update(&update(1031, 52), NOW), future);
    assert_eq!(intake.state_update(&update(1001, 52), NOW), Screened::Pass);
    assert_eq!(intake.state_update(&update(1030, 52), NOW), Screened::Pass);

    let older = Screened::Refuse(RejectReason::InputTick);
    let later = NOW.wrapping_add(10);
    assert_eq!(intake.state_update(&update(1031, 51), later), older);
    assert_eq!(
        intake.state_update(&update(1031, 52), later),
        Screened::Pass
    );
}

#[test]
fn ticks_may_wrap() {
    let now = Tick(u32::MAX - 1);
    let mut intake = Intake::new(&Limits::default(), now);
    let last = update(u32::MAX, u32::MAX);
    assert_eq!(intake.state_update(&last, now), Screened::Pass);
    assert_eq!(intake.state_update(&update(0, 0), now), Screened::Pass);
    assert_eq!(intake.state_update(&last, now), Screened::Drop);
}

#[test]
fn direction_allowlist() {
    let (vehicle, seat) = (1, Seat::Driver);
    let server_only = [
        ControlMessage::PlayerJoined {
            session: 1,
            name: "Ana".to_owned(),
        },
        ControlMessage::EntityExit { entity: 1 },
        ControlMessage::SeatGranted {
            vehicle,
            seat,
            vehicle_owner: Owner::Server,
        },
        ControlMessage::SeatDenied {
            vehicle,
            seat,
            reason: DenyReason::Occupied,
        },
        ControlMessage::OwnershipRevoked {
            entity: 1,
            reason: TakebackReason::Speed,
        },
        ControlMessage::TimeSync {
            server_tick: 1,
            client_tick: 1,
        },
        ControlMessage::EntitySpawned {
            entity: 1,
            kind: EntityKind::Vehicle,
            model: 1,
        },
        ControlMessage::Environment {
            version: 1,
            minute_of_day: 1,
            weather: 1,
        },
    ];
    let mut intake = intake();
    let (mut validator, rejects) = validator();
    for message in &server_only {
        let screened = intake.control(message, NOW);
        assert_eq!(screened, Screened::Refuse(RejectReason::Direction));
        let verdict = validator.refuse(CLIENT, NOW, RejectReason::Direction);
        assert_eq!(verdict, Verdict::Reject(RejectReason::Direction));
    }
    assert_eq!(rejects.get(), server_only.len() as u64);

    let allowed = [
        seat_request(),
        ControlMessage::SeatRelease { vehicle, seat },
        ControlMessage::SpawnFailed { entity: 1 },
        ControlMessage::ResourceWantList { wants: Vec::new() },
    ];
    for message in &allowed {
        assert_eq!(intake.control(message, NOW), Screened::Pass);
    }
}

/// How many of `count` messages in a row pass.
fn passed(intake: &mut Intake, message: &ControlMessage, count: usize, now: Tick) -> usize {
    let mut screen = || intake.control(message, now);
    let screened: Vec<_> = (0..count).map(|_| screen()).collect();
    let flood = Screened::Refuse(RejectReason::Flood);
    assert!(
        screened
            .iter()
            .all(|it| [Screened::Pass, flood].contains(it))
    );
    screened.iter().filter(|it| **it == Screened::Pass).count()
}

#[test]
fn control_messages_have_their_own_limits() {
    let mut intake = intake();
    let (vehicle, seat) = (1, Seat::Driver);
    let release = ControlMessage::SeatRelease { vehicle, seat };
    let failed = ControlMessage::SpawnFailed { entity: 1 };
    let create = ControlMessage::EntityCreateRequest {
        kind: EntityKind::Vehicle,
        model: 1,
        position: [0.0; 3],
        heading: 0.0,
    };
    assert_eq!(passed(&mut intake, &seat_request(), 20, NOW), 8);
    assert_eq!(passed(&mut intake, &release, 20, NOW), 8);
    assert_eq!(passed(&mut intake, &failed, 1, NOW), 1);
    assert_eq!(passed(&mut intake, &create, 5, NOW), 1, "shared");

    // 4 per second: 30 ticks give 4, and 7 ticks do not give one.
    let second = NOW.wrapping_add(30);
    assert_eq!(passed(&mut intake, &seat_request(), 20, second), 4);
    let early = second.wrapping_add(7);
    assert_eq!(passed(&mut intake, &seat_request(), 1, early), 0);
    let due = second.wrapping_add(8);
    assert_eq!(passed(&mut intake, &seat_request(), 2, due), 1);
    let much_later = NOW.wrapping_add(100_000);
    assert_eq!(passed(&mut intake, &seat_request(), 20, much_later), 8);
}

#[test]
fn spam_ends_in_a_disconnect() {
    let mut intake = intake();
    let (mut validator, rejects) = validator();
    let mut sent = 0;
    loop {
        sent += 1;
        if let Screened::Refuse(reason) = intake.control(&seat_request(), NOW)
            && validator.refuse(CLIENT, NOW, reason) == Verdict::Disconnect
        {
            break;
        }
    }
    assert_eq!((sent, rejects.get()), (28, 20), "the burst of 8, then 20");
}

#[test]
fn a_flood_of_datagrams_counts_once_per_second() {
    let mut intake = intake();
    let (mut validator, _) = validator();
    let mut disconnected = None;
    for tick in 0..1_000 {
        let now = NOW.wrapping_add(tick);
        if let Screened::Refuse(reason) = intake.flooded(now)
            && validator.refuse(CLIENT, now, reason) == Verdict::Disconnect
        {
            disconnected = Some(tick);
            break;
        }
    }
    assert_eq!(disconnected, Some(19 * 30), "20 seconds that have begun");
}
