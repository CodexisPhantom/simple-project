//! Criterion benchmark for the rate-limiter take path (D15; budget <= 250 ns).
//!
//! Run with `cargo bench -p sixm-security --bench rate_limit`. The budget is
//! derived from 128 clients at 30 messages/s: 3 840 takes/s at 250 ns each is
//! under 1 ms per second, 0.1 % of a core, and the receive path stays outside
//! the tick budget.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::SessionId;
use sixm_security::{BucketKey, RateLimiter, RatePolicy};
use sixm_telemetry::SystemClock;

fn rate_limit_take(c: &mut Criterion) {
    let mut limiter = RateLimiter::new(Arc::new(SystemClock));
    let key = BucketKey::Client {
        session: SessionId(1),
    };
    let policy = RatePolicy::new(1_000_000, u32::MAX);
    limiter.take(key, &policy).expect("warm up the bucket");

    c.bench_function("rate_limit_take", |b| {
        b.iter(|| black_box(limiter.take(black_box(key), black_box(&policy))));
    });
}

criterion_group!(benches, rate_limit_take);
criterion_main!(benches);
