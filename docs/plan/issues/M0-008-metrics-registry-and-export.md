# Metrics registry, histograms, snapshot, log-line export

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/sixm-telemetry, type/feature
- Size: M
- Depends on: M0-007
- Budget: B1 (<= 1 ms per frame)

## Context

Every budget of [performance.md](../performance.md#budgets) is policed by counters written on a hot
path: the client frame, the carrier fast path, the present hook, the server tick. The registry is
hand-written for that reason: a `Counter(AtomicU64)`, a `Gauge(AtomicI64)` and a
`Histogram { buckets: [AtomicU64; 16], sum, count, max }`, registered once at startup and returned as a
`Copy` handle, so recording is one relaxed atomic add plus a linear scan of the bucket bounds
([observability.md §5.1](../observability.md#51-the-registry)). No allocation, no locks, no
dependency; the `metrics` crate family is rejected there for a good reason.

The same snapshot feeds four writers (§5.4); this issue builds the first one, the metrics log line, and
leaves the overlay, the server console and the bot's `metrics.jsonl` to the issues that own them.

## Scope

- `crates/core/telemetry/src/metrics.rs`: `Counter`, `Gauge`, `Histogram`, `Registry`, `Sample` and the
  error type for a name registered twice; bounds sets from §5.1 (per-frame in µs
  `[50, 100, 250, 500, 750, 1000, 1500, 2000, 5000, +Inf]`, per-tick
  `[1000, 2000, 5000, 10000, 15000, 16600, 25000, 33333, +Inf]`; the 16600 bound is B5's budget
  inside the set, as §5.1 specifies).
- `crates/core/telemetry/src/metrics/registry.rs`: registration with a fixed name table, snapshot
  iteration in a stable order.
- `crates/core/telemetry/src/metrics/export.rs`: `log_line(&[Sample]) -> String`, the
  `event="metrics"` shape of §5.4 item 1; plus the plain table and the JSON line as pure functions of a
  snapshot, so the console (M3) and the bot (M3) reuse them.
- `crates/core/telemetry/benches/metrics_record.rs`: `metrics_record`, counter `add` and histogram
  `record`.
- `crates/core/common/src/logging.rs`: register the two log counters of §5.2 through the registry
  instead of keeping private atomics (small follow-up edit inside M0-001's file).

## Out of scope

- The periodic emitter thread: no module in the plan owns it (see Notes). This issue ships the line
  formatter, not the timer that calls it.
- Wiring counters into `sixm-host`, `sixm-net`, `sixm-sync`, `sixm-world` or `sixm-scripting`: each
  counter is registered by the issue that writes it.
- The dev overlay (M2-M3), the server console commands (M3), `sixm-bot`'s `metrics.jsonl` (M3).
- Prometheus, OpenTelemetry or any exporter crate.

## Acceptance criteria

- `cargo test -p sixm-telemetry` includes `metrics::tests::percentile_from_known_buckets` and
  `metrics::tests::snapshot_names_are_stable`, the second pinning the `sixm_*` names because a rename
  breaks dashboards (P6 row 2).
- `cargo test -p sixm-telemetry` includes `metrics::export::tests::log_line_shape`: the line starts with
  `event="metrics"`, carries every counter of the snapshot as a field, and is one line with no trailing
  newline requirement.
- `cargo test -p sixm-telemetry` includes `metrics::tests::duplicate_registration_is_an_error` and
  `metrics::tests::histogram_counts_overflow_bucket`.
- `cargo bench -p sixm-telemetry --bench metrics_record` reports counter `add` <= 20 ns and histogram
  `record` <= 40 ns, the numbers §2.4 derives its 1 µs per frame from (P6 benches table).
- The bench is gated by CI: the job of M0-004 collects it and fails on a 10% regression.
- `cargo clippy --workspace --all-targets -- -D warnings` stays green; no `unsafe` (the crate forbids
  it, so relaxed atomics only, no `AtomicU64::get_mut` tricks).

## Notes / references

- Open question: no module tree in the plan holds the sampler/emitter that logs one metrics line every
  `SIXM_METRICS_INTERVAL_MS`. §5.4 says "off the game thread (the host's sampler thread)" for the
  client, which is M1-M2 work in `sixm-host`; the server side has no owner until the M3 console. The
  formatter here is designed to be called from any thread and never to allocate on the recording side.
- Bucket array size: §5.1 shows `[AtomicU64; 16]` while the listed bound sets use 9 and 10 entries. The
  remaining slots are padding; a histogram built from `&'static [u64]` bounds must therefore not expose
  the raw array in its public shape.
- `Gauge` is `AtomicI64` because the RAM and bandwidth gauges can be negative on a delta; counters are
  unsigned. Both are `Copy` handles that are safe to store in a struct that lives on the game thread.
- The metrics line is the mechanism performance.md calls "logged every 10 s" for B1: one knob, set to
  10 000 ms for that window.
