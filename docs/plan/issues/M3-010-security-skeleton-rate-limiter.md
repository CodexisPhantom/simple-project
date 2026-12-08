# `sixm-security` skeleton, documented limits and the rate limiter

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-security, type/feature
- Size: M
- Depends on: M0-002, M0-003, M0-004
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

`sixm-security` is the crate every later control hangs on: tokens, admission, event schemas, rate
limits ([00-context.md §5.2](../../bootstrap/00-context.md)). Its work order starts with the skeleton
and the rate limiter because both are blockers for the M3 network core: the handshake needs the
admission types (M3-005), and every message class needs a bucket before M4 lets a client upload state
at 30 Hz.

The limiter is a token bucket, not a per-message timer: a client that legitimately batches three ticks
into one message at 100 ms RTT must not be throttled
([security.md §5.2](../security.md#52-ownership-and-movement-validation)), and a flood of 1 000 000
takes in one second must stay O(1) per take rather than degrade into a scan.

The size limits in `Limits` are the crate's own defaults (TTLs, rate defaults, cache sizes); the wire
caps themselves live in `sixm-proto::limits` (M3-001) and are referenced, never duplicated — one
number, one owner.

## Scope

- `crates/core/security/Cargo.toml`, `crates/core/security/src/lib.rs`: crate doc with the four
  headings, mod lines, re-exports, `#![forbid(unsafe_code)]`.
- `crates/core/security/src/error.rs`: one `Error` enum plus `Result<T>`, per M0-003.
- `crates/core/security/src/config.rs`: `Limits` — token and ticket TTLs, cache sizes, rate defaults,
  the message-size ceilings this crate enforces — every field with a documented default in this one
  file.
- `crates/core/security/src/audit.rs`: `AuditRecord` and the rate-limited emitter (a refused or
  suspicious event is recorded once per interval, never once per occurrence).
- `crates/core/security/src/rate.rs`: `RateLimiter` (token bucket over an injected `Clock`),
  `BucketKey`, `RatePolicy` — three key kinds (per connection, per account, per event name) and the
  sweep of idle buckets.
- `crates/core/security/tests/rate_buckets.rs`.
- `crates/core/security/benches/rate_limit.rs`: the take-path criterion benchmark.

## Out of scope

- Keys, signatures and token formats (M3-013, M3-019); admission policy (M3-005); event schemas
  (M3-017); capabilities (M6-012's neighbours, M6).
- Per-IP and per-account limits on the services (`sixm-services/rate_limit.rs`, M8-009) — different
  keys, different process.
- Enforcing a limit at a call site: each of M3-004, M3-005 and M6-007 calls the limiter and owns its
  own policy value.

## Acceptance criteria

- `cargo test -p sixm-security` passes and `cargo xtask layering` passes with the crate in
  `crates/core/`.
- Unit test `crates/core/security/tests/rate_buckets.rs`: bucket arithmetic at the boundary — a take
  at exactly the limit admits, the next one in the same instant refuses, refill after one interval
  admits exactly one, and a bucket with a large burst size admits the burst and then refuses.
- Unit test: an injected clock drives all TTL and refill logic; no test needs to sleep.
- A flood test takes 1 000 000 permits from one bucket in one virtual second; the take path is O(1)
  per call, proven by `cargo bench -p sixm-security --bench rate_limit` reporting `rate_limit_take` at
  or below 250 ns. Derivation: at 128 clients and 30 messages per second the server performs 3 840
  takes per second, so 250 ns each costs under 1 ms per second, 0.1 % of a core; the receive path is
  outside B5's tick budget and must not delay the socket.
- The sweep test: 10 000 idle buckets inserted and swept leave a bounded map, the swept count matches
  the expired count exactly, and no live bucket is evicted.
- `audit.rs` emits at most one record per interval per key: a test fires 1 000 refusals and counts one
  record.
- Every `Limits` field has a documented default and a unit test that asserts the parsed default equals
  the documented one (config loading from M0-002).
- A counting-allocator test asserts the take path allocates nothing in steady state (B8).

## Notes / references

- The bench file is not in a module tree: `crates/core/security/` is described in
  [security.md §1](../security.md#1-crates-and-modules) without a `benches/` directory and without a
  `Cargo.toml`-level bench target. D15 requires a criterion benchmark for every hot path and the brief
  names the rate limiter as one, so the directory is created here. Flagged as an open question for the
  plan owner.
- The three key kinds exist because M6 needs a per-event-name bucket and M4 needs a per-connection one;
  adding a fourth kind for per-account limits is an M8 decision, not this one.
- [security.md §1](../security.md#1-crates-and-modules) and
  [services.md §1](../services.md#1-crates-and-modules) name this module differently (`rate.rs` versus
  `rate_limit.rs`) and disagree about the crate's file layout. This issue follows security.md, which
  owns the crate.
- `Limits` never restates a number that `sixm-proto::limits` owns; a test asserts the two cannot
  diverge by reading both through one accessor.
