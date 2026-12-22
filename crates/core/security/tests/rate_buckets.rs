//! Token-bucket boundary, sweep, flood, audit and allocation tests.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use sixm_common::SessionId;
use sixm_security::{
    AuditEmitter, AuditKind, AuditRecord, AuditSubject, BucketKey, Error, EventId, Limits,
    RateLimiter, RatePolicy, ResourceId,
};
use sixm_telemetry::{Clock, VirtualClock};

const US_PER_SECOND: i64 = 1_000_000;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with unchanged layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn count_allocations<T>(f: impl FnOnce() -> T) -> (T, usize) {
    ALLOCATIONS.with(|_| {});
    COUNTING.with(|_| {});
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|counting| counting.set(true));
    let result = f();
    COUNTING.with(|counting| counting.set(false));
    let allocations = ALLOCATIONS.with(Cell::get);
    (result, allocations)
}

fn event_key(client: u32) -> BucketKey {
    BucketKey::Event {
        resource: ResourceId(3),
        event: EventId(7),
        client: SessionId(client),
    }
}

fn client_key(session: u32) -> BucketKey {
    BucketKey::Client {
        session: SessionId(session),
    }
}

#[test]
fn take_at_limit_admits_and_next_in_same_instant_refuses() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(clock);
    let key = event_key(1);
    let policy = RatePolicy::new(8, 1);

    assert_eq!(limiter.take(key, &policy), Ok(()));
    assert_eq!(
        limiter.take(key, &policy),
        Err(Error::RateLimited {
            key,
            retry_after_us: 125_000,
        })
    );
}

#[test]
fn refill_after_one_interval_admits_exactly_one() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
    let key = event_key(2);
    let policy = RatePolicy::new(8, 1);

    assert_eq!(limiter.take(key, &policy), Ok(()));
    assert!(limiter.take(key, &policy).is_err());

    // One microsecond short of the 125 ms interval still refuses.
    clock.advance(124_999);
    assert!(limiter.take(key, &policy).is_err());

    // Exactly one interval later one permit is available, and only one.
    clock.advance(1);
    assert_eq!(limiter.take(key, &policy), Ok(()));
    assert!(limiter.take(key, &policy).is_err());
}

/// `rate = 8, burst = 16`, the declaration most events have.
#[test]
fn a_declared_rate_admits_its_burst_then_exactly_its_rate() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
    let key = event_key(5);
    let policy = RatePolicy::new(8, 16);
    assert_eq!(policy, RatePolicy::with_double_burst(8));
    let mut admitted = || {
        (0..100)
            .filter(|_| limiter.take(key, &policy).is_ok())
            .count()
    };

    assert_eq!(admitted(), 16, "the burst");
    clock.advance(124_999);
    assert_eq!(admitted(), 0, "one microsecond early");
    clock.advance(1);
    assert_eq!(admitted(), 1);
    // A pause gives its permits back up to the burst and no further.
    for (seconds, permits) in [(1, 8), (10, 16), (60, 16)] {
        clock.advance(seconds * US_PER_SECOND);
        assert_eq!(admitted(), permits, "after {seconds} s");
    }
    // Sixty seconds of a client that never stops asking.
    let mut sustained = 0;
    for _ in 0..600 {
        clock.advance(US_PER_SECOND / 10);
        sustained += admitted();
    }
    assert_eq!(sustained, 480);
}

#[test]
fn zero_burst_policy_never_admits_and_reports_no_retry() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
    let key = client_key(4);
    let policy = RatePolicy::new(8, 0);

    assert_eq!(
        limiter.take(key, &policy),
        Err(Error::RateLimited {
            key,
            retry_after_us: i64::MAX,
        })
    );
    clock.advance(US_PER_SECOND);
    assert_eq!(
        limiter.take(key, &policy),
        Err(Error::RateLimited {
            key,
            retry_after_us: i64::MAX,
        })
    );
}

#[test]
fn large_burst_admits_the_burst_and_then_refuses() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(clock);
    let key = client_key(9);
    let policy = RatePolicy::new(10, 1_000);

    for permit in 0..1_000 {
        assert_eq!(limiter.take(key, &policy), Ok(()), "permit {permit}");
    }
    assert_eq!(
        limiter.take(key, &policy),
        Err(Error::RateLimited {
            key,
            retry_after_us: 100_000,
        })
    );
}

#[test]
fn all_three_key_kinds_have_independent_buckets() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(clock);
    let policy = RatePolicy::new(1, 1);
    let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, 30210));
    let keys = [event_key(1), client_key(1), BucketKey::Join { peer }];

    for key in keys {
        assert_eq!(limiter.take(key, &policy), Ok(()), "first take for {key:?}");
        assert!(
            limiter.take(key, &policy).is_err(),
            "second take for {key:?}"
        );
    }
    assert_eq!(limiter.len(), keys.len());
}

#[test]
fn flood_of_one_million_permits_in_one_virtual_second_stays_constant_time() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
    let key = client_key(42);
    let policy = RatePolicy::new(1_000_000, 1);

    for _ in 0..1_000_000 {
        limiter
            .take(key, &policy)
            .expect("one permit per microsecond");
        clock.advance(1);
    }
    assert_eq!(clock.monotonic_us().0, US_PER_SECOND);
    assert_eq!(limiter.len(), 1);
}

#[test]
fn sweep_removes_every_expired_bucket_and_keeps_live_ones() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter =
        RateLimiter::with_limits(Arc::clone(&clock) as Arc<dyn Clock>, &Limits::default());
    let policy = RatePolicy::new(1, 1);

    for id in 0..10_000u32 {
        limiter
            .take(client_key(id), &policy)
            .expect("idle bucket inserted");
    }
    assert_eq!(limiter.len(), 10_000);

    clock.advance(60 * US_PER_SECOND);
    let live_keys = [client_key(100_000), client_key(100_001), event_key(100_002)];
    for key in live_keys {
        limiter.take(key, &policy).expect("live bucket inserted");
    }

    assert_eq!(limiter.sweep(), 10_000);
    assert_eq!(limiter.len(), live_keys.len());
    for key in live_keys {
        assert!(limiter.contains_key(&key), "live bucket {key:?} evicted");
    }
    assert_eq!(limiter.sweep(), 0);
}

#[test]
fn audit_emitter_emits_one_record_for_a_thousand_refusals() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut emitter = AuditEmitter::new(clock);
    let record = AuditRecord::new(
        AuditKind::RateLimit,
        AuditSubject::Session(SessionId(5)),
        Some("bank"),
        "inbound event over its bucket",
    );

    let mut emitted = 0;
    for _ in 0..1_000 {
        if emitter.emit(record).is_some() {
            emitted += 1;
        }
    }
    assert_eq!(emitted, 1);
}

#[test]
fn audit_interval_and_suppressed_count_follow_the_injected_clock() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut emitter = AuditEmitter::new(Arc::clone(&clock) as Arc<dyn Clock>);
    let record = AuditRecord::new(
        AuditKind::SchemaViolation,
        AuditSubject::Peer("127.0.0.1:30210".parse().expect("valid socket")),
        None,
        "payload rejected",
    );

    let first = emitter.emit(record).expect("first record emits");
    assert_eq!(first.count, 1);
    for _ in 1..1_000 {
        assert!(emitter.emit(record).is_none());
    }

    clock.advance(5 * US_PER_SECOND - 1);
    assert!(emitter.emit(record).is_none());

    clock.advance(1);
    let next = emitter.emit(record).expect("interval elapsed");
    assert_eq!(next.count, 1_001);
}

#[test]
fn audit_sweep_removes_expired_windows_and_keeps_live_ones() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut emitter =
        AuditEmitter::with_limits(Arc::clone(&clock) as Arc<dyn Clock>, &Limits::default());

    for port in 0..10_000u16 {
        let record = AuditRecord::new(
            AuditKind::SchemaViolation,
            AuditSubject::Peer(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
            None,
            "stale peer",
        );
        assert!(emitter.emit(record).is_some(), "insert peer {port}");
    }

    clock.advance(5 * US_PER_SECOND - 1);
    assert_eq!(emitter.sweep(), 0);

    clock.advance(1);
    let live = AuditRecord::new(
        AuditKind::RateLimit,
        AuditSubject::Peer("127.0.0.1:40000".parse().expect("valid socket")),
        None,
        "live peer",
    );
    assert!(emitter.emit(live).is_some());
    assert_eq!(emitter.sweep(), 10_000);
    assert!(emitter.emit(live).is_none(), "live window was swept");

    clock.advance(5 * US_PER_SECOND);
    assert_eq!(emitter.sweep(), 1);
}

#[test]
fn audit_emitter_rate_limits_each_key_independently() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut emitter = AuditEmitter::new(clock);
    let session = AuditRecord::new(
        AuditKind::RateLimit,
        AuditSubject::Session(SessionId(1)),
        None,
        "over rate",
    );
    let peer = AuditRecord::new(
        AuditKind::RateLimit,
        AuditSubject::Peer("127.0.0.1:1".parse().expect("valid socket")),
        None,
        "over rate",
    );

    assert!(emitter.emit(session).is_some());
    assert!(emitter.emit(session).is_none());
    assert!(emitter.emit(peer).is_some());
    assert!(emitter.emit(peer).is_none());
}

#[test]
fn take_path_allocates_nothing_in_steady_state() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut limiter = RateLimiter::new(clock);
    let key = event_key(77);
    let policy = RatePolicy::new(0, 2_000);

    // Warm the key so its bucket exists before counting.
    limiter.take(key, &policy).expect("warm-up take");

    let ((), admitted_allocations) = count_allocations(|| {
        for _ in 0..1_000 {
            limiter.take(key, &policy).expect("steady-state take");
        }
    });
    assert_eq!(admitted_allocations, 0);

    // Drain the rest without counting, then count the refusal path too.
    for _ in 0..999 {
        limiter.take(key, &policy).expect("drain take");
    }
    let (refused, refused_allocations) = count_allocations(|| {
        let mut refused = 0;
        for _ in 0..100 {
            let result = limiter.take(key, &policy);
            assert!(result.is_err(), "bucket should be empty");
            refused += 1;
        }
        refused
    });
    assert_eq!(refused, 100);
    assert_eq!(refused_allocations, 0);
}
