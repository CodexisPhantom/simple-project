//! The baselines a client acked: which one a snapshot is encoded against, and when there is none
//! (networking.md §6).

mod scene;

use scene::{Client, Scene};
use sixm_common::Tick;
use sixm_proto::{AckWindow, SnapshotDecoder, SnapshotSeq};
use sixm_sync::{BaselineRing, EntityState, SnapshotConfig};
use sixm_world::{EntityKind, StateClaim};

const DEPTH: u16 = 32;

fn acking(seqs: &[u16]) -> AckWindow {
    let mut window = AckWindow::default();
    for &seq in seqs {
        window.record(SnapshotSeq(seq));
    }
    window
}

#[test]
fn baseline_ring_evicts_the_oldest_of_32_and_prefers_the_newest_ack() {
    let mut ring = BaselineRing::new(&SnapshotConfig::default());
    assert_eq!(ring.newest_acked(), None);
    for seq in 0..DEPTH {
        ring.push(SnapshotSeq(seq), &[]);
    }
    assert_eq!(ring.newest_acked(), None, "sent is not acked");

    ring.ack(acking(&[2, 5]));
    assert_eq!(ring.newest_acked(), Some(SnapshotSeq(5)));
    // An older window that arrives late changes nothing, nor does one of the future.
    ring.ack(acking(&[0, 1]));
    ring.ack(acking(&[900]));
    assert_eq!(ring.newest_acked(), Some(SnapshotSeq(5)));

    // 0 to 4 leave, then 5.
    for seq in DEPTH..DEPTH + 5 {
        ring.push(SnapshotSeq(seq), &[]);
    }
    assert!(ring.baseline(SnapshotSeq(4)).is_none());
    assert_eq!(ring.newest_acked(), Some(SnapshotSeq(5)));
    ring.push(SnapshotSeq(DEPTH + 5), &[]);
    assert!(ring.baseline(SnapshotSeq(5)).is_none());
    assert_eq!(ring.newest_acked(), None);
}

#[test]
fn baseline_ring_follows_the_sequence_when_it_wraps() {
    let mut ring = BaselineRing::new(&SnapshotConfig::default());
    let mut seq = SnapshotSeq(u16::MAX - 1);
    for _ in 0..4 {
        ring.push(seq, &[]);
        seq = seq.next();
    }
    ring.ack(acking(&[u16::MAX]));
    assert_eq!(ring.newest_acked(), Some(SnapshotSeq(u16::MAX)));
    ring.ack(acking(&[u16::MAX, 0]));
    assert_eq!(ring.newest_acked(), Some(SnapshotSeq(0)));
}

/// 32 snapshots of 80 entries of 24 bytes (networking.md §3), full or empty.
#[test]
fn baseline_ring_memory_is_bounded() {
    let mut scene = Scene::new(64, 16);
    let before = scene.client.ring.memory();
    for _ in 0..100 {
        scene.snapshot(|_| {});
    }
    assert_eq!(scene.client.ring.memory(), before);
    assert!(before <= 32 * 80 * 24, "{before} bytes");

    // A view beyond the configured entities is sent, but only what fits is kept.
    let mut crowd = Scene::new(70, 0);
    let before = crowd.client.ring.memory();
    assert_eq!(crowd.snapshot(|_| {}).full, 70);
    crowd.ack();
    let stats = crowd.snapshot(|_| {});
    assert_eq!((stats.records, stats.full), (70, 6));
    assert_eq!(crowd.client.ring.memory(), before);
}

/// The states of the ring are the ones the client decoded, to the last bit.
#[test]
fn baseline_ring_keeps_states_exactly() {
    let mut scene = Scene::new(5, 2);
    let (passenger, car) = (scene.entities[1], scene.entities[5]);
    scene
        .world
        .attach(passenger, car, sixm_world::Seat::RearLeft)
        .expect("attach");
    for step in 1..200 {
        scene.move_all(step);
        for (index, &entity) in scene.entities.iter().enumerate() {
            let odd = (step as f32 * 0.37 + index as f32).sin();
            let claim = StateClaim {
                position: Some([odd * 10.0, odd * 3.0, 20.0 - odd]),
                rotation: Some([odd * 7.0, odd, -odd]),
                velocity: Some([odd * 200.0, odd, -odd]),
                speed: Some(odd * 9.0),
                health: Some(step as u8),
                ..StateClaim::default()
            };
            scene.world.apply(entity, &claim, Tick(step)).expect("live");
        }
        scene.snapshot(|_| {});
        scene.ack();
        let sent: Vec<_> = scene.client.builder.sent().collect();
        assert_eq!(sent.len(), 7);
        for sent in sent {
            assert_eq!(scene.acked_state(sent.entity), Some(sent.state));
        }
    }
}

fn kind(state: EntityState) -> EntityKind {
    match state {
        EntityState::Ped(_) => EntityKind::Ped,
        EntityState::Vehicle(_) => EntityKind::Vehicle,
    }
}

/// A lookup starts after the one found last, which may only save time: whatever is asked for, in
/// whatever order, is found.
#[test]
fn a_baseline_finds_its_records_in_any_order() {
    let mut scene = Scene::acked(6, 3);
    let ring = &scene.client.ring;
    let seq = ring.newest_acked().expect("acked");
    let sent: Vec<_> = scene.client.builder.sent().collect();
    let ask = |ring: &BaselineRing, index: usize| {
        let snapshot = ring.baseline(seq).expect("in the ring");
        let state = snapshot.state(sent[index].handle, kind(sent[index].state));
        assert_eq!(state, Some(sent[index].state), "{index}");
    };
    // Backwards, the same twice, then peds and vehicles in turns.
    for index in [8, 7, 6, 5, 4, 3, 2, 1, 0, 4, 4, 0, 6, 1, 7, 5, 8] {
        ask(ring, index);
    }
    // The look after the last record of a kind, then fewer of them than before it.
    ask(ring, 5);
    for gone in [5, 4] {
        scene.client.ring.remove(sent[gone].handle);
    }
    let ring = &scene.client.ring;
    let snapshot = ring.baseline(seq).expect("in the ring");
    assert_eq!(snapshot.state(sent[5].handle, kind(sent[5].state)), None);
    for index in [3, 0, 8] {
        ask(ring, index);
    }
}

#[test]
fn full_resend_when_stale() {
    let mut scene = Scene::acked(7, 3);
    for age in 1..=DEPTH {
        assert_eq!(scene.snapshot(|_| {}).full, 0, "{age} snapshots after it");
    }
    let mut datagram = Vec::new();
    assert_eq!(scene.snapshot(|bytes| datagram = bytes.to_vec()).full, 10);
    let header = *SnapshotDecoder::new(&datagram).expect("header").header();
    assert_eq!(header.baseline, None);

    // One ack is all it takes to recover.
    scene.ack();
    assert_eq!(scene.snapshot(|_| {}).full, 0);
}

/// Loses 1 % of the snapshots and 1 % of the acks, and once every ack for two seconds. Acks come
/// back two snapshots later.
#[test]
fn no_state_older_than_window() {
    const SNAPSHOTS: u32 = 70_000;
    let mut scene = Scene::new(7, 3);
    let mut random = 0x9e37_79b9_u32;
    let mut lost = || {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random.is_multiple_of(100)
    };
    let mut applied = AckWindow::default();
    let mut in_flight = [None; 2];
    let (mut full, mut oldest) = (0, 0);
    for index in 0..SNAPSHOTS {
        scene.move_all(index);
        let mut header = None;
        let stats = scene.snapshot(|datagram| {
            header = Some(*SnapshotDecoder::new(datagram).expect("header").header());
        });
        let header = header.expect("a datagram");
        assert_eq!(header.seq, SnapshotSeq(index as u16));
        match header.baseline {
            Some(baseline) => {
                let age = header.seq.0.wrapping_sub(baseline.0);
                assert!((1..=DEPTH).contains(&age), "{age} snapshots old");
                assert!(applied.contains(baseline) || age > 7, "never applied");
                assert_eq!(stats.full, 0);
                oldest = oldest.max(age);
            }
            None => {
                assert_eq!(stats.full, 10);
                full += 1;
            }
        }
        if !lost() {
            applied.record(header.seq);
        }
        let silent = (30_000..30_040).contains(&index);
        in_flight.rotate_left(1);
        if let Some(window) = in_flight[0].take() {
            scene.client.ring.ack(window);
        }
        in_flight[1] = (!lost() && !silent).then_some(applied);
    }
    // The first snapshots, and the end of the silence: 1 % of loss alone never causes one.
    println!("{full} full snapshots, baseline up to {oldest} snapshots old");
    assert!((3..20).contains(&full), "{full} full snapshots");
    assert_eq!(oldest, DEPTH, "the silence used the whole ring");
}

#[test]
fn idle_ped_24_bits() {
    let mut scene = Scene::acked(1, 0);
    let mut datagram = Vec::new();
    let stats = scene.snapshot(|bytes| datagram = bytes.to_vec());
    assert_eq!((stats.full, stats.record_bits), (0, 24));
    // Eleven bytes of header, two of handle, then the mask.
    assert_eq!((datagram.len(), datagram[13]), (14, 0));
}

/// networking.md §10.2, with acks that take 150 ms to come back.
#[test]
fn d1_bandwidth() {
    let mut scene = Scene::acked(7, 3);
    let mut bytes = 0;
    for tick in 1..=20_u16 {
        scene.move_all(tick.into());
        let stats = scene.snapshot(|_| {});
        // 1 065 bits: 133 bytes and one bit.
        assert_eq!((stats.record_bits, stats.full), (977, 0), "tick {tick}");
        assert_eq!(stats.bytes, 134);
        bytes += stats.bytes;
        scene.client.ack(SnapshotSeq(tick.saturating_sub(2)));
    }
    const ECHO_AND_CONTROL: usize = 37 * 30 + 200;
    assert_eq!(bytes + ECHO_AND_CONTROL, 3_990);
}

/// An entity that left and came back is new to the client, whatever its old handle was.
#[test]
fn an_exit_removes_the_entity_from_every_snapshot() {
    let mut scene = Scene::acked(3, 2);
    scene.snapshot(|_| {});
    scene.ack();
    for entity in [scene.entities[1], scene.entities[4]] {
        let handle = scene.handles.free(entity).expect("announced");
        scene.client.ring.remove(handle);
        for seq in [0, 1] {
            let snapshot = scene.client.ring.baseline(SnapshotSeq(seq)).expect("kept");
            for kind in [EntityKind::Ped, EntityKind::Vehicle] {
                assert_eq!(snapshot.state(handle, kind), None, "snapshot {seq}");
            }
        }
    }
    let stats = scene.snapshot(|_| {});
    assert_eq!((stats.records, stats.unknown, stats.full), (3, 2, 0));

    for entity in [scene.entities[1], scene.entities[4]] {
        scene.handles.handle_for(entity).expect("room");
    }
    let stats = scene.snapshot(|_| {});
    assert_eq!((stats.records, stats.full), (5, 2));
}

#[test]
fn a_ring_of_no_snapshots_still_works() {
    let mut scene = Scene::new(1, 0);
    scene.client = Client::new(&SnapshotConfig {
        baselines: 0,
        ..SnapshotConfig::default()
    });
    assert_eq!(scene.snapshot(|_| {}).full, 1);
    scene.ack();
    assert_eq!(scene.snapshot(|_| {}).full, 0);
    assert_eq!(scene.snapshot(|_| {}).full, 1);
}
