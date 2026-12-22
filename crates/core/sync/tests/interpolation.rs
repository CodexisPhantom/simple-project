//! Where and when a client shows the entities of others (networking.md §9).

use std::f32::consts::TAU;

use sixm_common::Tick;
use sixm_proto::{MovementState, Occupancy, PedFlags, PedState, VehicleFlags, VehicleState};
use sixm_sync::interpolation::SAMPLES;
use sixm_sync::{EntityState, InterpolationBuffer, InterpolationClock, Rates, Source, TickTime};

const TICK_HZ: u16 = 30;
const TICK_US: i64 = 33_333;
/// One way, at 100 ms of round trip.
const LATENCY_US: i64 = 50_000;
const RATES: Rates = Rates {
    tick_hz: TICK_HZ,
    snapshot_hz: 20,
    interp_delay_ms: 100,
};

fn ped(x: f32) -> EntityState {
    EntityState::Ped(PedState {
        position: [x, 0.0, 30.0],
        yaw: 0.0,
        movement: MovementState::Run,
        speed: 5.0,
        health: 100,
        flags: PedFlags::ON_FOOT,
    })
}

/// At 30 m/s along x, which is 1 m per tick.
fn vehicle(x: f32) -> EntityState {
    EntityState::Vehicle(VehicleState {
        position: [x, 0.0, 30.0],
        rotation: [0.0; 3],
        velocity: [30.0, 0.0, 0.0],
        flags: VehicleFlags::ENGINE_ON,
        occupancy: Occupancy::EMPTY,
    })
}

fn buffer(samples: &[(u32, EntityState)]) -> InterpolationBuffer {
    let mut buffer = InterpolationBuffer::new(TICK_HZ);
    for (tick, state) in samples {
        buffer.push(Tick(*tick), state);
    }
    buffer
}

fn at(ticks: f32) -> TickTime {
    TickTime {
        tick: Tick(ticks as u32),
        fraction: ticks.fract(),
    }
}

#[track_caller]
fn assert_near(value: f32, expected: f32) {
    assert!((value - expected).abs() < 1e-4, "{value}, not {expected}");
}

/// Where an entity is shown along x, and why.
#[track_caller]
fn show(buffer: &mut InterpolationBuffer, ticks: f32) -> (f32, Source) {
    let shown = buffer.sample(at(ticks)).expect("a state");
    assert_eq!(shown.at, at(ticks));
    let x = match shown.state {
        EntityState::Ped(ped) => ped.position[0],
        EntityState::Vehicle(vehicle) => vehicle.position[0],
    };
    (x, shown.source)
}

#[test]
fn interp_between_samples_is_on_the_segment() {
    let mut buffer = buffer(&[(10, ped(1.0)), (12, ped(3.0))]);
    for (ticks, x) in [(10.0, 1.0), (10.5, 1.5), (11.0, 2.0), (11.75, 2.75)] {
        assert_eq!(show(&mut buffer, ticks), (x, Source::Between));
    }
    assert_eq!(show(&mut buffer, 12.0), (3.0, Source::Between), "the end");
}

#[test]
fn interp_between_samples_bridges_a_lost_snapshot() {
    // Snapshots of ticks 10, 11, 13 and 14; the one of tick 13 is lost.
    let mut buffer = buffer(&[(10, ped(0.0)), (11, ped(1.0)), (14, ped(4.0))]);
    for (ticks, x) in [(10.5, 0.5), (11.0, 1.0), (12.5, 2.5), (13.0, 3.0)] {
        assert_eq!(show(&mut buffer, ticks), (x, Source::Between));
    }
}

#[test]
fn interp_between_samples_turns_the_short_way() {
    let facing = |yaw: f32| match ped(0.0) {
        EntityState::Ped(state) => EntityState::Ped(PedState { yaw, ..state }),
        other @ EntityState::Vehicle(_) => other,
    };
    let middle = |from: f32, to: f32| {
        let mut buffer = buffer(&[(10, facing(from)), (12, facing(to))]);
        match buffer.sample(at(11.0)).expect("a state").state {
            EntityState::Ped(state) => state.yaw,
            EntityState::Vehicle(_) => unreachable!("a ped"),
        }
    };
    assert_near(middle(1.0, 2.0), 1.5);
    assert_near(middle(TAU - 0.3, 0.1), TAU - 0.1);
    assert_near(middle(0.1, TAU - 0.3), TAU - 0.1);
    let north = middle(TAU - 0.2, 0.2);
    assert!((0.0..TAU).contains(&north), "{north}");
    assert!(north.min(TAU - north) < 1e-4, "{north}");
}

#[test]
fn interp_between_samples_mixes_every_part_of_a_vehicle() {
    let state = |x: f32, angles: [f32; 3], speed: f32| {
        EntityState::Vehicle(VehicleState {
            position: [x, -x, 2.0 * x],
            rotation: angles,
            velocity: [speed, 0.0, -speed],
            flags: VehicleFlags::ENGINE_ON,
            occupancy: Occupancy::EMPTY,
        })
    };
    let (first, second) = ([0.2, TAU - 0.1, 1.0], [0.4, 0.1, 3.0]);
    let mut buffer = buffer(&[
        (10, state(2.0, first, 10.0)),
        (12, state(4.0, second, 20.0)),
    ]);
    let shown = buffer.sample(at(10.5)).expect("a state").state;
    let EntityState::Vehicle(shown) = shown else {
        panic!("a vehicle");
    };
    assert_eq!(shown.position, [2.5, -2.5, 5.0]);
    assert_eq!(shown.velocity, [12.5, 0.0, -12.5]);
    for (angle, expected) in shown.rotation.into_iter().zip([0.25, TAU - 0.05, 1.5]) {
        assert_near(angle, expected);
    }
}

#[test]
fn what_has_nothing_in_between_changes_at_its_tick() {
    let dead = match ped(1.0) {
        EntityState::Ped(state) => EntityState::Ped(PedState {
            movement: MovementState::Dead,
            health: 0,
            ..state
        }),
        other @ EntityState::Vehicle(_) => other,
    };
    let mut buffer = buffer(&[(10, ped(0.0)), (12, dead)]);
    let mut health = |ticks| match buffer.sample(at(ticks)).expect("a state").state {
        EntityState::Ped(state) => (state.movement, state.health),
        EntityState::Vehicle(_) => unreachable!("a ped"),
    };
    assert_eq!(health(11.9), (MovementState::Run, 100));
    assert_eq!(health(12.0), (MovementState::Dead, 0));
}

#[test]
fn nobody_glides_from_the_door_into_the_seat() {
    let seated = |x| match ped(x) {
        EntityState::Ped(ped) => EntityState::Ped(PedState {
            flags: ped.flags.with(PedFlags::ATTACHED),
            ..ped
        }),
        vehicle => vehicle,
    };
    let mut buffer = buffer(&[(10, ped(0.0)), (12, seated(2.0)), (14, ped(5.0))]);
    let shown = [10.0, 11.9, 12.0, 13.9, 14.0].map(|ticks| show(&mut buffer, ticks).0);
    assert_eq!(shown, [0.0, 0.0, 2.0, 2.0, 5.0]);
}

#[test]
fn an_entity_appears_where_it_is_first_known() {
    assert!(buffer(&[]).sample(at(1.0)).is_none());
    let mut buffer = buffer(&[(10, ped(1.0)), (12, ped(3.0))]);
    assert_eq!(show(&mut buffer, 7.0), (1.0, Source::Oldest));
    assert_eq!(show(&mut buffer, 11.0), (2.0, Source::Between));
}

/// A ped stays, then goes in 100 ms to where it should be; it never jumps.
#[test]
fn interp_extrapolation_cap_holds_a_ped_and_blends() {
    let mut buffer = buffer(&[(10, ped(0.0)), (12, ped(2.0))]);
    assert_eq!(show(&mut buffer, 12.5), (2.0, Source::Held));
    assert_eq!(show(&mut buffer, 20.0), (2.0, Source::Held));

    // It went on at 1 m per tick. At tick 21 it is 7 m from where it stands.
    buffer.push(Tick(20), &ped(10.0));
    buffer.push(Tick(30), &ped(20.0));
    let shown = [21.0, 21.5, 22.0, 22.5, 23.0, 24.0].map(|ticks| {
        let (x, source) = show(&mut buffer, ticks);
        assert_eq!(source, Source::Between);
        x
    });
    // One of the three ticks of the blend went by when tick 21 is shown.
    for (x, expected) in shown.into_iter().zip([
        2.0 + 9.0 / 3.0,
        2.0 + 9.5 / 2.0,
        2.0 + 10.0 * 2.0 / 3.0,
        2.0 + 10.5 * 2.5 / 3.0,
        13.0,
        14.0,
    ]) {
        assert_near(x, expected);
    }
}

#[test]
fn interp_extrapolation_cap_stops_a_vehicle_after_100_ms() {
    let mut buffer = buffer(&[(10, vehicle(0.0)), (12, vehicle(2.0))]);
    for (ticks, x, source) in [
        (12.0, 2.0, Source::Between),
        (13.0, 3.0, Source::Extrapolated),
        (14.5, 4.5, Source::Extrapolated),
        (15.5, 5.0, Source::Held),
        (30.0, 5.0, Source::Held),
    ] {
        let (shown, found) = show(&mut buffer, ticks);
        assert_near(shown, x);
        assert_eq!(found, source, "at {ticks}");
    }
}

#[test]
fn states_may_come_in_any_order_and_the_oldest_leave() {
    let mut buffer = buffer(&[(14, ped(4.0)), (10, ped(0.0)), (12, ped(9.0))]);
    buffer.push(Tick(12), &ped(2.0));
    assert_eq!(show(&mut buffer, 11.0), (1.0, Source::Between));
    assert_eq!(show(&mut buffer, 13.0), (3.0, Source::Between));
    assert_eq!(buffer.depth(at(13.0)), 2);
    assert_eq!(buffer.depth(at(10.0)), 3);

    for tick in 15..30 {
        buffer.push(Tick(tick), &ped(tick as f32 - 10.0));
    }
    // One that is older than all is of no use.
    buffer.push(Tick(11), &ped(500.0));
    assert_eq!(buffer.depth(at(5.0)), SAMPLES);
    assert_eq!(show(&mut buffer, 5.0), (12.0, Source::Oldest));
}

/// Between two sights of an entity it is not known what it did.
#[test]
fn a_long_gap_is_not_a_movement() {
    let mut buffer = buffer(&[(10, ped(0.0)), (12, ped(0.0)), (100, ped(80.0))]);
    assert_eq!(show(&mut buffer, 97.0), (80.0, Source::Oldest));
}

#[test]
fn ticks_wrap() {
    let mut buffer = InterpolationBuffer::new(TICK_HZ);
    buffer.push(Tick(u32::MAX), &ped(0.0));
    buffer.push(Tick(1), &ped(2.0));
    let shown = buffer.sample(TickTime {
        tick: Tick(0),
        fraction: 0.5,
    });
    let expected = ped(1.5);
    assert_eq!(shown.map(|shown| shown.state), Some(expected));
}

/// Lets snapshots arrive at 20 Hz for 20 s, each later than the way takes by what `late_us` gives,
/// and shows 60 frames per second. Gives the delay at the end.
fn arrivals(rates: &Rates, late_us: impl Fn(i64) -> i64) -> f32 {
    let mut clock = InterpolationClock::new(rates, Tick(0), LATENCY_US);
    let mut last: Option<TickTime> = None;
    for frame in 0..1_200_i64 {
        let now = LATENCY_US + frame * 16_667;
        if frame % 3 == 0 {
            let index = frame / 3;
            let tick = index * 3 / 2;
            let arrival = tick * TICK_US + LATENCY_US + late_us(index);
            clock.observe_arrival(Tick(tick as u32), arrival);
        }
        let shown = clock.render_time(now);
        if let Some(last) = last {
            let step = shown.after(last);
            assert!((0.4..0.6).contains(&step), "{step} ticks in one frame");
        }
        last = Some(shown);
    }
    clock.delay_ms()
}

#[test]
fn interp_delay_adaptation_follows_the_jitter_within_its_limits() {
    let steady = |_| 0;
    assert_near(arrivals(&RATES, steady), 100.0);
    // One arrival in ten is 30 ms late, so the 95th percentile is.
    let some_late = |index: i64| i64::from(index % 10 == 0) * 30_000;
    let delay = arrivals(&RATES, some_late);
    assert!((129.0..131.0).contains(&delay), "{delay} ms");
    // One in fifty is not worth a longer delay.
    let few_late = |index: i64| i64::from(index % 50 == 0) * 30_000;
    let delay = arrivals(&RATES, few_late);
    assert!((99.9..101.0).contains(&delay), "{delay} ms");
    let bad = |index: i64| i64::from(index % 5 == 0) * 400_000;
    assert_near(arrivals(&RATES, bad), 250.0);
}

#[test]
fn interp_delay_adaptation_stays_above_what_the_server_says() {
    let steady = |_| 0;
    for (told, expected) in [(0, 100.0), (180, 180.0), (400, 400.0)] {
        let rates = Rates {
            interp_delay_ms: told,
            ..RATES
        };
        assert_near(arrivals(&rates, steady), expected);
    }
}

/// `TimeSync` once per second, 50 ms each way and up to 10 ms more: the tick this side counts is
/// the one that arrives now, to 5 ms.
#[test]
fn clock_from_timesync_is_right_to_5_ms() {
    let start = 7_000_000;
    let mut clock = InterpolationClock::new(&RATES, Tick(1_000), start + LATENCY_US + 9_000);
    let mut jitter = 1_u32;
    for second in 1..=60_i64 {
        jitter = jitter.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let late = LATENCY_US + i64::from(jitter >> 16) % 10_000;
        let sent = second * 30 * TICK_US;
        clock.time_sync(Tick(1_000 + second as u32 * 30), start + sent + late);
        if second < 10 {
            continue;
        }
        let now = start + sent + 500_000;
        let shown = clock.render_time(now);
        let expected = (now - start - LATENCY_US - 100_000) as f32 / TICK_US as f32;
        let off_ms = (shown.since(Tick(1_000)) - expected) * 1_000.0 / 30.0;
        assert!(off_ms.abs() < 5.0, "{off_ms} ms off after {second} s");
    }
}

/// The whole of it for a minute, at 100 ms of round trip: a runner is never without news, and is
/// shown where it was to 2 cm.
#[test]
fn a_steady_link_never_stalls() {
    // 7 m/s around a circle of 20 m.
    let place = |ticks: f64| {
        let angle = ticks / 30.0 * 7.0 / 20.0;
        [20.0 * angle.cos(), 20.0 * angle.sin()].map(|axis| axis as f32)
    };
    let state = |tick: u32| match ped(0.0) {
        EntityState::Ped(ped) => {
            let [x, y] = place(f64::from(tick));
            EntityState::Ped(PedState {
                position: [x, y, 30.0],
                ..ped
            })
        }
        other @ EntityState::Vehicle(_) => other,
    };
    let mut clock = InterpolationClock::new(&RATES, Tick(0), LATENCY_US);
    let mut buffer = InterpolationBuffer::new(TICK_HZ);
    let mut next = 0;
    for frame in 0..3_600_i64 {
        let now = LATENCY_US + frame * 16_667;
        while i64::from(next) * TICK_US + LATENCY_US <= now {
            if next % 3 != 0 {
                clock.observe_arrival(Tick(next), i64::from(next) * TICK_US + LATENCY_US);
                buffer.push(Tick(next), &state(next));
            }
            next += 1;
        }
        let at = clock.render_time(now);
        let Some(shown) = buffer.sample(at).filter(|it| it.source != Source::Oldest) else {
            assert!(frame < 12, "no state at frame {frame}");
            continue;
        };
        assert_eq!(shown.source, Source::Between, "frame {frame}");
        assert!(buffer.depth(at) >= 3, "frame {frame}: {}", buffer.depth(at));
        let EntityState::Ped(ped) = shown.state else {
            panic!("a ped");
        };
        let [x, y] = place(f64::from(at.since(Tick(0))));
        let off = (ped.position[0] - x).hypot(ped.position[1] - y);
        assert!(off < 0.02, "{off} m at frame {frame}");
    }
}
