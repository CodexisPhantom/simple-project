# `sixm-server`: fixed-tick simulation thread, I/O queues and tick metrics

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, area/sixm-world, area/sixm-server, type/feature
- Size: M
- Depends on: M3-003, M3-004, M3-007, M0-007, M0-008
- Budget: B5 (<= 16.6 ms CPU per tick, 30 Hz fixed), B8 (0 allocations per tick in steady state)

## Context

Simulation never runs inside an async task (D16): the tokio thread owns sockets, the tick thread owns
world state, and they talk through lock-free SPSC queues
([networking.md §4](../networking.md#4-tick-and-snapshot-rates),
[00-context.md §3 D16](../../bootstrap/00-context.md)). Without this split every later sync feature
would be built on the wrong footing, and B5 could not be measured at all because the tick would be
preempted by socket work.

The tick is 30 Hz fixed, 33.333 ms, an absolute `u32` counter from server start that wraps after 4.5
years. `TimeSync` on the control stream runs at 1 Hz to keep the client's interpolation clock inside
±5 ms. Observability drives the measurement half: the per-tick duration histogram, the overrun
counter and the `perf` numbers the server console prints
([observability.md §5.3](../observability.md#53-server-counters), work order row 10).

## Scope

- `crates/core/net/src/queue.rs`: the SPSC queues between the tokio thread and the simulation thread —
  inbound messages in, outbound messages out, bounded, with a full-queue policy that drops datagrams
  and counts them rather than blocking the socket.
- `crates/core/world/src/tick.rs`: `WorldTick` — drain the inbound queue, apply updates, advance the
  tick, fill the outbound queue.
- `apps/server/src/main.rs`: process start, tokio runtime, the named tick thread, wiring of transport,
  registry, world and telemetry; no logic beyond that (rule 6 of `00-context.md` §5.3).
- `crates/core/world/benches/tick.rs`: the empty-tick criterion benchmark.
- The tick counters: `sixm_server_tick_us` histogram, `tick_overruns_total` counter, and the 10 s log
  line carrying them (names from [observability.md §5.3](../observability.md#53-server-counters)).
- `TimeSync` emission at 1 Hz on the control stream.

## Out of scope

- The world's columns and entity allocation (M3-007); this issue calls them, it does not define them.
- Snapshot building, interest selection and delta encode (M4) — the tick's output is an empty record
  list until then.
- The console that prints the numbers (M3-011); this issue only produces them.
- mimalloc and the M9 per-tick profiling spans.

## Acceptance criteria

- Integration: the server runs 10 000 ticks; the measured tick period is 33.333 ms ± one tick and the
  cumulative drift over the run is below one tick period (networking tests row 10).
- Unit test on the queues: full queue drops and counts instead of blocking, empty queue returns
  immediately, and the producer never waits on the consumer (a test that fills from one thread while
  the consumer sleeps).
- `cargo bench -p sixm-world --bench tick` reports `world_tick_empty` at or below 50 µs; the M0-004
  gate fails CI on a regression over 10 percent.
- `sixm_server_tick_us` (p50/p95/p99/max) and `tick_overruns_total` appear in the 10 s log line and in
  the metrics snapshot; a test tick body that sleeps past 16.6 ms increments `tick_overruns_total`
  exactly once and logs one `warn` line (observability tests row 10).
- A counting-allocator build of the tick over 1 000 ticks in steady state reports zero allocations
  (B8).
- The tick body asserts `std::thread::current().name() == Some("sixm-sim")`, and a test fails if the
  tick is ever driven from inside the tokio runtime.
- `TimeSync` reaches a connected client once per second (asserted in the bot log at 1 Hz ±100 ms).

## Notes / references

- The queue capacity and the drop policy are the first place a bandwidth problem becomes visible; the
  drop counter is a metric from day one so M4 and M9 can see it rather than infer it.
- Open question 14 of [networking.md](../networking.md#open-questions) (one simulation thread plus one
  tokio thread at 128 players) is answered in M9. `WorldTick` groups work per client from the start so
  a second snapshot thread is a shard, not a rewrite.
- The `sixm-server` skeleton has no module tree of its own; [services.md §1](../services.md#1-crates-and-modules)
  names `main.rs`, `config.rs`, `license.rs`, `admission.rs`, `listing.rs`. This issue touches
  `main.rs` and `config.rs` only.
