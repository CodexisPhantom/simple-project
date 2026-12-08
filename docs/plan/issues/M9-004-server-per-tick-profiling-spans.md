# Server per-tick profiling spans and report

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/server, area/observability, type/feature, status/provisional
- Size: M
- Depends on: M9-003, M3-006, M6-013, M0-008
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick)

## Context

[../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
step 5 says: profile the top three costs at the breaking step with `tracing` spans plus a sampling
profiler, fix, repeat. The server tick currently has one number for the whole body
(`sixm_server_tick_us`, [../observability.md#53-server-counters](../observability.md#53-server-counters))
and no per-step split, so "the top cost" cannot be named, only the total.

The tick's steps are already written down in
[../architecture.md#one-server-tick](../architecture.md#one-server-tick): validate updates, apply to the
world, dispatch net events, run scripts, ownership decisions, interest management, delta building and
encoding. This issue makes each of those measurable per tick, ranking them by share, so that M9-007 to
M9-009 have a report as their input instead of a guess.

## Scope

- `tracing` spans around each tick step, in the modules that own them:
  `crates/core/sync/src/validate.rs` (validation), `crates/core/world/src/tick.rs` (apply and advance),
  `crates/core/sync/src/ownership.rs` (ownership decisions), `crates/core/sync/src/interest.rs`
  (interest), `crates/core/sync/src/snapshot.rs` and `crates/core/sync/src/delta.rs` (delta and encode).
  The scripting step is already instrumented by `sixm-scripting` (M6-013) and is read from there.
- Per-span duration aggregation using the existing histograms of M0-008
  ([../observability.md#51-the-registry](../observability.md#51-the-registry)); a disabled span must cost
  nothing, which the crate's compile-time filter already gives on the server.
- A report: the ranked table of spans with p50/p99 and share of the tick, taken at the breaking step of
  M9-003. Surfaces are the server console `perf` command that
  [../performance.md#how-each-budget-is-measured](../performance.md#how-each-budget-is-measured) names for
  B5, and one file in the run directory for the publication.
- A sampling-profiler capture of the same step, kept next to the report so a span's share can be checked
  against a stack-level view.
- Name the top three costs in the report, ranked, each with the module and the line of code the profile
  attributes them to.

## Out of scope

- Fixing anything. The report is the input for M9-007, M9-008 and M9-009.
- Client-side profiling: B1 is measured by the client's own brackets and the dev overlay, and M9 is about
  the server process.
- A continuous profiling service, dashboards or long-term retention.
- Sub-microsecond precision inside a span: per-tick spans at 16.6 ms scale do not need it, and adding it
  would cost more than it measures.

## Acceptance criteria

- `metrics` and the new `perf` command on a dev server print one row per tick step with p50, p99 and percent
  of tick, ordered by share, verified against a run with 8 bots and one with 32.
- Overhead is negligible: the `world_tick_empty` bench in `crates/core/world/benches/` stays <= 50 µs with
  spans compiled in, and a tick with spans enabled but not exported measures within 1% of the same tick
  with them disabled, both numbers quoted in the pull request.
- No allocation: the counting-allocator run of M9-011 reports 0 allocations for a tick at 128 bots, spans
  included.
- The report for the M9-003 breaking step is written to the run directory, ranks three costs, and each one
  names a module path and the function that carries it.
- The share column sums to within 5% of `sixm_server_tick_us` p50 for the same step, which proves the split
  is complete rather than a sample of convenient steps.
- M9-007, M9-008 and M9-009 each cite this report's row 1, 2 and 3 respectively in their own Notes.

## Notes / references

- Spikes that can change this issue: none. No M1 spike reaches the server process: spikes 1–12 are about
  the game side and the client transport. M1-005 changes N and therefore the numbers in the report, not
  the code that produces them.
- Open question, for the owner: which sampling profiler. [../performance.md](../performance.md) says "a
  sampling profiler" without naming one, and no module tree in the plan has a home for it. Candidates: a
  `pprof`-style crate behind a developer feature in `sixm-telemetry`, or an external profiler driven by the
  run script (`perf` on the Linux server). The second keeps the dependency out of the workspace, which
  matters because rule 7 of
  [../architecture.md#conventions-inside-every-crate](../architecture.md#conventions-inside-every-crate)
  puts every dependency in `[workspace.dependencies]` and rule 6 keeps apps logic-free.
- Open question: the `perf` command's home. The console skeleton is M3-011 and the observability plan's
  module tree does not list a server console module, so the file that gains the verb is decided by the
  owner, not invented here.
- Reporting overhead per span on the sim thread must stay inside B5's headroom: 8 spans × 4 histograms ×
  40 ns ([../observability.md#51-the-registry](../observability.md#51-the-registry)) is 1.3 µs per tick,
  0.008% of 16.6 ms. That arithmetic is why per-tick spans are acceptable here at all.
- Related: ADR-0015, [../observability.md#53-server-counters](../observability.md#53-server-counters).
