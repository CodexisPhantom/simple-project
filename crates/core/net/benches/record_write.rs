//! The recorder's cost on the network thread, and what its writer thread sustains.
//!
//! Budgets (M3-014): one 640-byte record into the ring <= 200 ns on the caller, and at least
//! 50 MB/s from ring to file. A client capture needs about 7 kB/s, so the second only proves that the recorder
//! cannot be what stalls the socket. Run with `cargo bench -p sixm-net --bench record_write`.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use sixm_net::record::{
    CaptureRole, MAX_PAYLOAD, RING_RECORDS, RecordConfig, RecordHeader, RecordKind, Recording,
};
use sixm_telemetry::SystemClock;

/// Half the ring, so that no push of a batch can find it full.
const BATCH: u64 = RING_RECORDS as u64 / 2;

fn record_write(c: &mut Criterion) {
    let path = std::env::temp_dir().join(format!("sixm-bench-{}.sixmrec", std::process::id()));
    let start = || {
        let header = RecordHeader::new(CaptureRole::Client, "bench");
        // Far below the free space of any machine that builds this, and above what one run needs.
        let config = RecordConfig { max_mb: 2_000 };
        Recording::create(&path, &config, &header, Arc::new(SystemClock), None).expect("create")
    };
    let payload = [0x5Au8; MAX_PAYLOAD];

    let mut group = c.benchmark_group("record_write");
    group.measurement_time(Duration::from_secs(2));
    group.warm_up_time(Duration::from_millis(500));
    group.bench_function("ring_push_640", |b| {
        b.iter_custom(|iterations| {
            let recording = start();
            let connection = recording.handle().connection();
            let (mut spent, mut pushed) = (Duration::ZERO, 0);
            while pushed < iterations {
                let batch = BATCH.min(iterations - pushed);
                let started = Instant::now();
                for _ in 0..batch {
                    connection.record(RecordKind::DatagramIn, black_box(&payload));
                }
                spent += started.elapsed();
                pushed += batch;
                // The wait for the writer is not the caller's cost.
                while recording.summary().written < pushed {
                    std::thread::yield_now();
                }
            }
            assert_eq!(recording.finish().dropped, 0);
            spent
        });
    });

    group.throughput(Throughput::Bytes(BATCH * MAX_PAYLOAD as u64));
    group.bench_function("ring_to_file", |b| {
        b.iter_custom(|iterations| {
            let recording = start();
            let connection = recording.handle().connection();
            let started = Instant::now();
            for batch in 1..=iterations {
                for _ in 0..BATCH {
                    connection.record(RecordKind::DatagramIn, black_box(&payload));
                }
                while recording.summary().written < batch * BATCH {
                    std::thread::yield_now();
                }
            }
            assert_eq!(recording.finish().dropped, 0);
            started.elapsed()
        });
    });
    group.finish();
    std::fs::remove_file(&path).ok();
}

criterion_group!(benches, record_write);
criterion_main!(benches);
