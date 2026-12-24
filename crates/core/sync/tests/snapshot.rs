//! Snapshots against the numbers of networking.md §5 and §10.

mod scene;

use std::f32::consts::TAU;

use scene::{Client, Scene};
use sixm_common::{EntityId, Tick};
use sixm_proto::control::Seat;
use sixm_proto::{
    Baseline, BitWriter, CoordCodec, HandleTable, Record, SnapshotDecoder, SnapshotHeader,
    SnapshotSeq, TARGET_DATAGRAM_PAYLOAD,
};
use sixm_sync::{EntityState, SnapshotConfig, SnapshotStats};
use sixm_world::{EntityKind, MovementState, StateClaim, World};

fn apply(scene: &mut Scene, entity: EntityId, claim: StateClaim) {
    scene
        .world
        .apply(entity, &claim, Tick(1))
        .expect("a live entity");
}

/// The header is 88 bits. 7 x 83 + 3 x 132 more make 1 065 bits: 133.1 bytes, so 134 are sent.
#[test]
fn snapshot_size_d1() {
    let mut scene = Scene::acked(7, 3);
    scene.move_all(1);
    let mut sizes = Vec::new();
    let stats = scene.snapshot(|datagram| sizes.push(datagram.len()));
    assert_eq!(88 + stats.record_bits, 1_065);
    assert_eq!(sizes, [134]);
    assert_eq!((stats.records, stats.bytes), (10, 134));
}

/// 939 bytes are a header and 80 records; the second datagram repeats the header, as its part 1.
#[test]
fn snapshot_size_saturated() {
    let mut scene = Scene::acked(64, 16);
    scene.move_all(1);
    let mut datagrams = Vec::new();
    let stats = scene.snapshot(|datagram| datagrams.push(datagram.to_vec()));
    assert_eq!((88 + stats.record_bits).div_ceil(8), 939);
    assert_eq!((stats.records, stats.datagrams), (80, 2));

    let headers: Vec<_> = datagrams
        .iter()
        .map(|datagram| *SnapshotDecoder::new(datagram).expect("header").header())
        .collect();
    let expected = SnapshotHeader {
        tick: Tick(1),
        seq: SnapshotSeq(1),
        baseline: Some(SnapshotSeq(0)),
        part: 0,
        is_last: false,
    };
    let second = SnapshotHeader {
        part: 1,
        is_last: true,
        ..expected
    };
    assert_eq!(headers, [expected, second]);
    let sizes: Vec<_> = datagrams.iter().map(Vec::len).collect();
    assert!(sizes.iter().all(|&size| size <= TARGET_DATAGRAM_PAYLOAD));
    assert_eq!(stats.bytes, sizes.iter().sum::<usize>());
}

/// The widths of networking.md §5.3 and §5.4, one field at a time.
#[test]
fn record_bits() {
    const EMPTY: u32 = 24;
    let none = StateClaim::default();
    let cost = |kind: EntityKind, claim: StateClaim| {
        let mut scene = match kind {
            EntityKind::Ped => Scene::acked(1, 0),
            EntityKind::Vehicle => Scene::acked(0, 1),
        };
        let entity = scene.entities[0];
        apply(&mut scene, entity, claim);
        scene.snapshot(|_| {}).record_bits - EMPTY
    };
    let near = Some([1.0, -50.0, 20.0]);
    let far = Some([1_000.0, -50.0, 20.0]);
    let rotation = Some([1.0, 0.0, 0.0]);
    for (claim, ped, vehicle) in [
        (none, 0, 0),
        (
            StateClaim {
                position: near,
                ..none
            },
            36,
            42,
        ),
        (
            StateClaim {
                position: far,
                ..none
            },
            69,
            69,
        ),
        (StateClaim { rotation, ..none }, 12, 30),
        (
            StateClaim {
                flags: Some(1),
                ..none
            },
            4,
            6,
        ),
        // Fields of the other kind cost nothing.
        (
            StateClaim {
                velocity: rotation,
                ..none
            },
            0,
            30,
        ),
        (
            StateClaim {
                speed: Some(1.0),
                ..none
            },
            6,
            0,
        ),
        (
            StateClaim {
                health: Some(1),
                ..none
            },
            8,
            0,
        ),
        (
            StateClaim {
                movement: Some(MovementState::Run),
                ..none
            },
            5,
            0,
        ),
    ] {
        assert_eq!(cost(EntityKind::Ped, claim), ped, "ped {claim:?}");
        assert_eq!(
            cost(EntityKind::Vehicle, claim),
            vehicle,
            "vehicle {claim:?}"
        );
    }

    let moving = |peds, vehicles| {
        let mut scene = Scene::acked(peds, vehicles);
        scene.move_all(1);
        scene.snapshot(|_| {}).record_bits
    };
    assert_eq!((moving(1, 0), moving(0, 1)), (83, 132));

    // Four occupants: a seat mask and four handles.
    let mut scene = Scene::acked(4, 1);
    let seats = [
        sixm_world::Seat::Driver,
        sixm_world::Seat::FrontRight,
        sixm_world::Seat::RearLeft,
        sixm_world::Seat::RearRight,
    ];
    let vehicle = scene.entities[4];
    for (index, seat) in seats.into_iter().enumerate() {
        let ped = scene.entities[index];
        scene.world.attach(ped, vehicle, seat).expect("attach");
    }
    // Each ped changes its flags: it is attached now.
    let bits = scene.snapshot(|_| {}).record_bits;
    assert_eq!(bits, 5 * EMPTY + 4 * 4 + 68);
}

/// networking.md §5.5: half a step on each of three axes.
#[test]
fn quantization_error() {
    let steps = [
        CoordCodec::PED_REL,
        CoordCodec::VEHICLE_REL,
        CoordCodec::ABSOLUTE,
    ]
    .map(|codec| codec.step());
    assert_eq!(steps[..2], [0.007_812_5, 0.031_25]);
    assert!((steps[2] - 0.01).abs() < 1e-7);

    let mut scene = Scene::acked(1, 1);
    let mut worst = [0.0_f32; 2];
    for index in 0..20_000_u32 {
        // A client that keeps acking, or its baseline would leave the ring.
        if index % 16 == 15 {
            scene.ack();
        }
        // Three unrelated sweeps over the ped's range of 16 m.
        let offset = |factor: f32| (index as f32 * factor).fract() * 30.0 - 15.0;
        let moved = [offset(0.618_034), offset(0.414_214), offset(0.732_051)];
        for entity in scene.entities.clone() {
            let base = position(&scene.acked_state(entity).expect("acked"));
            let target = std::array::from_fn(|axis| base[axis] + moved[axis]);
            apply(
                &mut scene,
                entity,
                StateClaim {
                    position: Some(target),
                    ..StateClaim::default()
                },
            );
        }
        scene.snapshot(|_| {});
        for (sent, worst) in scene.client.builder.sent().iter().zip(&mut worst) {
            let (shown, real) = (position(&sent.state), scene.world.position(sent.entity));
            let real = real.expect("live");
            let error = (0..3).map(|axis| (shown[axis] - real[axis]).powi(2));
            *worst = worst.max(error.sum::<f32>().sqrt());
        }
    }
    let [ped, vehicle] = worst.map(|metres| metres * 1_000.0);
    println!("worst error: ped {ped} mm, vehicle {vehicle} mm");
    assert!((6.0..6.8).contains(&ped), "{ped} mm");
    assert!((24.0..27.1).contains(&vehicle), "{vehicle} mm");
}

fn position(state: &EntityState) -> [f32; 3] {
    match state {
        EntityState::Ped(ped) => ped.position,
        EntityState::Vehicle(vehicle) => vehicle.position,
    }
}

/// A driver in a car, both new to the client.
fn driver_and_car() -> Scene {
    let mut scene = Scene::new(1, 1);
    let [ped, car] = scene.entities[..] else {
        unreachable!("two entities");
    };
    let claim = StateClaim {
        position: Some([1.5, -2.25, 3.0]),
        rotation: Some([TAU / 4.0, 0.0, 0.0]),
        speed: Some(3.0),
        movement: Some(MovementState::InVehicle),
        health: Some(200),
        ..StateClaim::default()
    };
    apply(&mut scene, ped, claim);
    let claim = StateClaim {
        position: Some([10.0, 20.0, -1.0]),
        rotation: Some([TAU / 4.0, 0.0, TAU / 2.0]),
        velocity: Some([1.0, -2.5, 0.0]),
        flags: Some(1),
        ..StateClaim::default()
    };
    apply(&mut scene, car, claim);
    scene
        .world
        .attach(ped, car, sixm_world::Seat::Driver)
        .expect("attach");
    scene
}

/// The datagram of [`driver_and_car`], written field by field from the tables of §5.2 to §5.4.
fn golden(buf: &mut [u8]) -> &[u8] {
    let mut out = BitWriter::new(buf);
    let mut bits = |value: u32, width: u8| out.write_bits(value, width).expect("room");
    let signed = |value: i32| value as u32 & ((1 << 23) - 1);
    let speed = |value: i32| value as u32 & ((1 << 10) - 1);
    for (value, width) in [
        // Kind, tick, sequence, no baseline, part 0, the last one, record count, padding.
        (1, 3),
        (1, 32),
        (0, 16),
        (0, 16),
        (0, 7),
        (1, 1),
        (2, 12),
        (0, 1),
        // Ped: handle 0, all fields, centimetres, a quarter turn, in vehicle, 3 m/s in eighths,
        // health, attached.
        (0, 16),
        (0b0111_1110, 8),
        (signed(150), 23),
        (signed(-225), 23),
        (signed(300), 23),
        (1_024, 12),
        (10, 5),
        (24, 6),
        (200, 8),
        (0b0010, 4),
        // Vehicle: handle 1, all fields, three angles, quarters of m/s, engine on, handle 0 in
        // the first seat.
        (1, 16),
        (0b0011_1110, 8),
        (signed(1_000), 23),
        (signed(2_000), 23),
        (signed(-100), 23),
        (256, 10),
        (0, 10),
        (512, 10),
        (speed(4), 10),
        (speed(-10), 10),
        (0, 10),
        (1, 6),
        (0b0001, 4),
        (0, 16),
    ] {
        bits(value, width);
    }
    out.finish().expect("finishes")
}

/// Reads a full snapshot as a client that knows the scene's entities.
fn decode(
    datagram: &[u8],
    world: &World,
    handles: &HandleTable,
) -> sixm_proto::Result<Vec<EntityState>> {
    let mut input = SnapshotDecoder::new(datagram)?;
    let mut states = Vec::new();
    while let Some(record) = input.next(|handle| {
        Some(match world.kind(handles.resolve(handle)?)? {
            EntityKind::Ped => Baseline::Ped(None),
            EntityKind::Vehicle => Baseline::Vehicle(None),
        })
    })? {
        states.push(match record {
            Record::Ped(_, state) => EntityState::Ped(state),
            Record::Vehicle(_, state) => EntityState::Vehicle(state),
        });
    }
    Ok(states)
}

#[test]
fn golden_datagram_round_trip() {
    let mut scene = driver_and_car();
    let mut buf = [0; 128];
    let golden = golden(&mut buf);
    let mut sent = Vec::new();
    scene.snapshot(|datagram| sent.push(datagram.to_vec()));
    assert_eq!(sent, [golden]);

    let states = decode(golden, &scene.world, &scene.handles).expect("decodes");
    let known: Vec<_> = scene
        .client
        .builder
        .sent()
        .iter()
        .map(|sent| sent.state)
        .collect();
    assert_eq!(states, known, "both ends hold the same state");
    let [EntityState::Ped(ped), EntityState::Vehicle(car)] = states[..] else {
        panic!("{states:?}");
    };
    // Written in full, these values lose nothing but the centimetre.
    assert_eq!((ped.speed, ped.health), (3.0, 200));
    assert_eq!(car.velocity, [1.0, -2.5, 0.0]);
    assert_eq!(
        car.occupancy.get(Seat::Driver),
        scene.handles.lookup(scene.entities[0])
    );
    for (shown, real) in ped.position.into_iter().zip([1.5, -2.25, 3.0]) {
        assert!((shown - real).abs() < 0.005, "{shown} {real}");
    }
}

#[test]
fn a_truncated_datagram_is_rejected() {
    let scene = driver_and_car();
    let mut buf = [0; 128];
    let golden = golden(&mut buf);
    for length in 0..golden.len() {
        assert!(
            decode(&golden[..length], &scene.world, &scene.handles).is_err(),
            "{length} bytes"
        );
    }
}

#[test]
fn a_client_that_sees_nobody_gets_the_header() {
    let mut scene = Scene::new(0, 0);
    let expected = SnapshotStats {
        datagrams: 1,
        bytes: 11,
        ..SnapshotStats::default()
    };
    assert_eq!(scene.snapshot(|_| {}), expected);
}

/// None of these may reach the wire: the client would drop the rest of the datagram, or show the
/// entity somewhere it is not.
#[test]
fn entities_that_cannot_be_sent_are_left_out_and_counted() {
    let mut scene = Scene::new(4, 0);
    scene.world.despawn(scene.entities[0]);
    scene.handles.free(scene.entities[1]);
    let outside = StateClaim {
        position: Some([0.0, 0.0, 41_950.0]),
        ..StateClaim::default()
    };
    let entity = scene.entities[2];
    apply(&mut scene, entity, outside);
    let stats = scene.snapshot(|_| {});
    assert_eq!((stats.unknown, stats.out_of_range), (2, 1));
    let sent: Vec<_> = scene
        .client
        .builder
        .sent()
        .iter()
        .map(|sent| sent.entity)
        .collect();
    assert_eq!(sent, [scene.entities[3]]);
}

/// A full snapshot of a crowd takes more than two datagrams, and every record is in one of them.
#[test]
fn a_full_snapshot_takes_the_datagrams_it_needs() {
    let mut scene = Scene::new(64, 16);
    let mut decoded = 0;
    let (mut datagrams, mut sizes) = (Vec::new(), Vec::new());
    scene.snapshot(|datagram| {
        sizes.push(datagram.len());
        datagrams.push(datagram.to_vec());
    });
    for datagram in &datagrams {
        decoded += decode(datagram, &scene.world, &scene.handles)
            .expect("decodes alone")
            .len();
    }
    assert_eq!((decoded, sizes.len()), (80, 3), "{sizes:?}");

    // A payload no record fits in is raised, not looped on.
    scene.client = Client::new(&SnapshotConfig {
        datagram_payload: 1,
        ..SnapshotConfig::default()
    });
    assert_eq!(scene.snapshot(|_| {}).records, 80);
}
