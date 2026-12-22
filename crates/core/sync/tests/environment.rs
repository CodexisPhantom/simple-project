//! What the server says of the time and the weather, and to whom (networking.md §4.1).

use sixm_common::Tick;
use sixm_proto::control::frame_control;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD};
use sixm_sync::{Environment, EnvironmentConfig};

fn environment() -> Environment {
    Environment::new(
        EnvironmentConfig {
            weather: 4,
            ..EnvironmentConfig::default()
        },
        Tick(0),
    )
}

fn read(message: &ControlMessage) -> (u32, u16, u16) {
    match *message {
        ControlMessage::Environment {
            version,
            minute_of_day,
            weather,
        } => (version, minute_of_day, weather),
        ref other => panic!("{other:?}"),
    }
}

/// What each bucket is told at `now`.
fn tick(environment: &mut Environment, now: u32) -> Vec<(u16, (u32, u16, u16))> {
    let mut out = Vec::new();
    environment.tick(Tick(now), &mut out);
    out.iter()
        .map(|(bucket, message)| (*bucket, read(message)))
        .collect()
}

#[test]
fn environment_broadcast() {
    let mut environment = environment();
    assert_eq!(read(&environment.enter(0, Tick(0))), (1, 600, 4));
    assert_eq!(read(&environment.enter(1, Tick(60))), (2, 602, 4));
    assert_eq!(tick(&mut environment, 61), []);

    // Only the bucket that changed hears of it, once.
    environment.set(1, 5, 7, Tick(62));
    assert_eq!(tick(&mut environment, 62), [(1, (3, 5, 7))]);
    assert_eq!(tick(&mut environment, 63), []);
    assert_eq!(environment.minute_of_day(0, Tick(62)), 602);

    // Everyone hears the heartbeat, 30 s after the last time.
    assert_eq!(tick(&mut environment, 900), [(0, (4, 630, 4))]);
    assert_eq!(tick(&mut environment, 962), [(1, (5, 35, 7))]);

    // Whoever changes bucket gets something newer than all it heard before.
    assert_eq!(read(&environment.enter(0, Tick(963))), (6, 632, 4));
}

#[test]
fn the_clock_goes_around() {
    let mut environment = environment();
    environment.set(0, 1_439, 0, Tick(0));
    assert_eq!(environment.minute_of_day(0, Tick(29)), 1_439);
    assert_eq!(environment.minute_of_day(0, Tick(30)), 0);
    let day = 30 * 24 * 60;
    assert_eq!(environment.minute_of_day(0, Tick(7 * day)), 1_439);
}

/// The class of 12 bytes that networking.md §10 counts with.
#[test]
fn a_message_is_small() {
    let message = ControlMessage::Environment {
        version: u32::MAX,
        minute_of_day: 1_439,
        weather: u16::MAX,
    };
    let length = frame_control(&message, &mut [0; MAX_DATAGRAM_PAYLOAD]).expect("a frame");
    assert!(length <= 14, "{length} bytes");
}
