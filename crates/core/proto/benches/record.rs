//! Criterion benchmarks for one ped and one vehicle record (networking.md §6,
//! row 6: `encode_ped_record` <= 100 ns, `encode_vehicle_record` <= 150 ns,
//! `decode_record` <= 60 ns).
//!
//! Run with `cargo bench -p sixm-proto --bench record`. An iteration handles
//! eight records and the reported time is divided by eight: 83-bit records
//! start at every bit offset once that way, not only at the aligned first one.

use std::hint::black_box;
use std::time::Instant;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};
use sixm_common::Tick;
use sixm_proto::{
    Baseline, EntityHandle, MovementState, Occupancy, PedFlags, PedState, SnapshotDecoder,
    SnapshotEncoder, SnapshotHeader, SnapshotSeq, VehicleFlags, VehicleState,
};

const HEADER: SnapshotHeader = SnapshotHeader {
    tick: Tick(1),
    seq: SnapshotSeq(2),
    baseline: Some(SnapshotSeq(1)),
    part: 0,
    is_last: true,
};

const PED_BASE: PedState = PedState {
    position: [100.0, 200.0, 30.0],
    yaw: 0.0,
    movement: MovementState::Idle,
    speed: 0.0,
    health: 200,
    flags: PedFlags::ON_FOOT,
};
const PED: PedState = PedState {
    position: [101.0, 199.5, 30.1],
    yaw: 1.5,
    movement: MovementState::Sprint,
    speed: 7.0,
    ..PED_BASE
};
const VEHICLE_BASE: VehicleState = VehicleState {
    position: [500.0, -500.0, 20.0],
    rotation: [0.0; 3],
    velocity: [0.0; 3],
    flags: VehicleFlags::NONE,
    occupancy: Occupancy::EMPTY,
};
const VEHICLE: VehicleState = VehicleState {
    position: [502.0, -501.0, 20.1],
    rotation: [1.0, 0.1, 6.2],
    velocity: [20.0, -10.0, 0.5],
    flags: VehicleFlags::ENGINE_ON,
    ..VEHICLE_BASE
};

/// Records per iteration.
const RECORDS: u32 = 8;

const HANDLE: EntityHandle = EntityHandle::from_bits(7);

/// Measures `datagram`, which handles [`RECORDS`] records, per record.
fn per_record(bencher: &mut Bencher<'_>, mut datagram: impl FnMut()) {
    bencher.iter_custom(|iterations| {
        let start = Instant::now();
        for _ in 0..iterations {
            datagram();
        }
        start.elapsed() / RECORDS
    });
}

fn encode(buf: &mut [u8], mut write: impl FnMut(&mut SnapshotEncoder<'_>)) -> usize {
    let mut out = SnapshotEncoder::new(buf, &HEADER).expect("header fits");
    for _ in 0..RECORDS {
        write(&mut out);
    }
    out.finish().expect("finishes").len()
}

fn write_ped(out: &mut SnapshotEncoder<'_>) {
    let written = out.write_ped(HANDLE, black_box(&PED), Some(&PED_BASE));
    black_box(written.expect("encodes").expect("fits"));
}

fn write_vehicle(out: &mut SnapshotEncoder<'_>) {
    let written = out.write_vehicle(HANDLE, black_box(&VEHICLE), Some(&VEHICLE_BASE));
    black_box(written.expect("encodes").expect("fits"));
}

fn record(c: &mut Criterion) {
    let mut group = c.benchmark_group("record");
    let mut buf = [0; 640];

    group.bench_function("encode_ped_record", |b| {
        per_record(b, || {
            black_box(encode(&mut buf, write_ped));
        });
    });
    group.bench_function("encode_vehicle_record", |b| {
        per_record(b, || {
            black_box(encode(&mut buf, write_vehicle));
        });
    });

    let len = encode(&mut buf, write_ped);
    group.bench_function("decode_record", |b| {
        per_record(b, || {
            let mut input = SnapshotDecoder::new(black_box(&buf[..len])).expect("header reads");
            while let Some(record) = input
                .next(|_| Some(Baseline::Ped(Some(&PED_BASE))))
                .expect("record reads")
            {
                black_box(record);
            }
        });
    });
    group.finish();
}

criterion_group!(benches, record);
criterion_main!(benches);
