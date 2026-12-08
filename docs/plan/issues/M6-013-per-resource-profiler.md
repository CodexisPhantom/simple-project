# Per-resource profiler

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-004, M6-009
- Budget: B5 (<= 16.6 ms CPU per tick), B1 (<= 1 ms per frame)

## Context

Counters per resource per side, sampled every tick and aggregated with an EWMA over 300 ticks, surfaced as
`resmon` in the server console, as NDJSON from `sixm resmon --json`, and in the client's dev overlay
([scripting.md](../scripting.md#75-per-resource-profiler)). It is D18 item 5 and the M6 exit criterion's
"per-resource profiler output exported". This is work-order step 17. The device it feeds already exists:
`sixm_scripting::profiler` writes `sixm_server_script_cpu_us_per_tick` and `sixm_client_script_cpu_us`
([observability.md](../observability.md#53-server-counters)).

## Scope

- `crates/core/scripting/src/profiler.rs`: counters (CPU ms per tick, memory against the cap, live
  threads, events in and out per second, export calls, errors, budget overruns, pending spawn tickets),
  sampling, the EWMA over 300 ticks, `ProfilerSnapshot` and `ResourceProfile`, counter reset.
- The NDJSON record of [scripting.md](../scripting.md#75-per-resource-profiler), one line per resource per
  second per side.
- `resmon` in the server console as a table, and `resmon` on the client behind developer mode.
- The two telemetry histograms: wiring them to `sixm-telemetry`'s registry (M0-008) rather than a second
  counter store.
- `apps/cli/src/command/resmon.rs`: attach to a dev server and print the stream (the CLI shell is M6-015;
  this issue owns the printing of this record).

## Out of scope

- The `sixm` CLI's argument parsing and exit codes: M6-015.
- The client overlay's rendering: M7-005. The client's `resmon` output is the console form until then.
- The M9 per-tick profiling spans, the published scaling curve, and the top-three cost hunt: M9.
- Metrics rotation and the metrics log line: M0-008, M0-009.

## Acceptance criteria

- `cargo test -p sixm-scripting profiler::` covers the EWMA arithmetic against a hand-computed sequence, a
  counter reset, and the NDJSON shape against the one-line example of §7.5 byte for byte.
- `resmon` output for two resources at different CPU figures is asserted as a table in a server test
  (`cargo test -p sixm-server --test resmon_table`).
- Sampling costs <= 10 µs per resource per tick, asserted in the test body
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 17).
- In-game check, recorded in the M6 exit report: the client's `resmon` row for a busy resource stays under
  the 0.4 ms script slice over a 60 s session, and the profiler's CPU figure agrees with an external
  profile within 20%.
- `sixm resmon --json` emits one line per resource per second for the two-resource fixture, valid JSON,
  parseable back into `ResourceProfile`.
- Counting allocator: the per-tick sampling for 16 resources adds no steady-state allocation (B8).

## Notes / references

- Spikes that can change this issue: M1-010 (the sampling cost and every per-call number it feeds), M1-003
  (if the carrier fires more than once per frame, the client reports per invocation and §7.5's per-tick
  wording changes).
- Budget mapping: sampling sits inside B5 on the server and B1 on the client; 16 resources at 10 µs is
  160 µs of the 4 ms server slice.
- Open question inherited from [observability.md](../observability.md#open-questions) question 8: is a
  per-resource histogram cheap enough to record inside the tick, or must the profiler aggregate and publish
  once per second? This issue assumes aggregation in the profiler with the histogram written once per
  second, and that decision belongs with the M6 owner.
- No bench file is named for the profiler in the plan's `benches/` list; the sampling figure is asserted in
  the test body until M0-004's harness has a path for it — open question.
