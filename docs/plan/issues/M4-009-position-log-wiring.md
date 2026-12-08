# Position log wiring and the D1 comparison

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/telemetry, area/client, type/feature
- Size: M
- Depends on: M3-012, M4-006, M4-007
- Budget: B1 (<= 1 ms CPU added to the game thread; 10 position samples per tick <= 1 µs)

## Context

The D1 threshold is a *display* error compared between the owner's log and the observer's log, so the two
logs must share one time axis: the server tick ([observability.md §6.1](../observability.md#61-timeline)).
Logging the render tick instead would charge the interpolation delay to the error — a sprinting ped at
8 m/s over 100 ms is already 0.8 m, past the whole foot budget — so the observer writes `sample_tick`
(render tick minus `interp_delay`) and `CLOCK` records once a second, and the tool refuses a run whose
clock uncertainty exceeds one tick.

M3-012 built the format, the writer ring, the reader and `compare`. This issue wires the two roles into
the processes, turns the comparison into a verdict against [ADR-0001](../decisions/0001-mvp-scope.md), and
makes its exclusions visible. Observability work-order row 12's M4 half is exactly this.

## Scope

- Owner role: the client and the bot write the state they simulated, each tick, at the server tick the
  server assigned to that update (30 Hz, independent of the 30 Hz update and 20 Hz snapshot rates).
- Observer role: the client writes each remote entity's displayed state plus `sample_tick` and the
  `extrapolated` flag, once per rendered frame.
- `crates/core/telemetry/src/position_log/compare.rs`: `Thresholds` (foot 0.5 m, vehicle 2.0 m, join 60
  ticks, grace 60 ticks), per-kind statistics (count, matched, gaps, mean, p50, p95, p99, max, the 20
  worst samples with ticks), the join check
  (`observer.join_visible - owner.own_spawn_done <= 60`) and the clock-uncertainty refusal.
- The grace window: samples inside 2 s after `own_spawn_done` or `ownership_gained` are excluded and
  every exclusion is printed ([observability.md §6.3](../observability.md#63-comparison-and-the-d1-thresholds)).
- A gap (a tick the owner never logged) is reported as a gap, never interpolated.
- The `sixm_client_position_log_errors_total` path: a write error makes the comparison report "owner log
  incomplete" instead of a number.
- Wiring the writer into the bot's teardown: `apps/bot/src/report.rs`, `apps/bot/src/run.rs`.

## Out of scope

- The `cargo xtask exit-test` command line, the markdown table, the JSON file and the exit codes:
  [M4-014](M4-014-xtask-exit-test-cli.md). The format, the writer, the reader and `compare` landed in
  M3-012.
- Running the recorded D1 session and publishing the numbers:
  [M4-012](M4-012-d1-exit-test-and-recorded-run.md).
- Launcher export of the session directory: M5.
- The netcode recording and replay format: M3-014 and [M4-010](M4-010-bot-recording-and-replay.md).

## Acceptance criteria

- `sixm-bot --scenario walk` for 60 s writes both roles (one owner file, one observer file); the
  comparison reports `matched > 0` and a join inside 60 ticks, the check
  [observability.md](../observability.md#p6-tests-and-benches) P6 rows 12-14 name.
- `cargo test -p sixm-telemetry compare_thresholds` asserts a single sample over 0.5 m on foot produces a
  violation, and a vehicle sample over 2 m likewise, on synthetic pairs.
- `cargo test -p sixm-telemetry compare_gap` asserts a missing owner tick is counted as a gap and the
  affected observer sample is not matched.
- `cargo test -p sixm-telemetry compare_grace` asserts exactly the samples in the 2 s window after
  `own_spawn_done` and after `ownership_gained` are excluded, and that each exclusion is printed.
- `cargo test -p sixm-telemetry compare_clock` refuses a run whose worst `CLOCK` uncertainty exceeds one
  tick (33 333 µs) and prints the worst uncertainty next to the error otherwise.
- `cargo test -p sixm-telemetry observer_sample_tick` asserts `sample_tick = render_tick - interp_delay`
  for a recorded frame sequence, so the 150 ms display latency is not charged to the error.
- `cargo test -p sixm-telemetry write_error_incomplete` shows a `sixm_client_position_log_errors_total`
  above zero turning the verdict into "owner log incomplete" rather than a wrong number.
- Record volume matches the estimate: an owner writes about 3.5 MB per 30 minutes and an observer of 10
  entities about 17 MB ([observability.md §6.2](../observability.md#62-file-format)), asserted over a
  1-minute run within 20 %.
- `crates/core/telemetry/benches/position_log_write.rs` keeps sample encode <= 100 ns and 10 samples per
  tick <= 1 µs, unchanged from M0's bench: B1's position-sample share of the frame.

## Notes / references

- [ADR-0001](../decisions/0001-mvp-scope.md) owns the thresholds; [ADR-0025](../decisions/0025-telemetry-crate.md)
  put the format in `sixm-telemetry` so `xtask` and `sixm-bot` can both read it.
- Open question, recorded: [observability.md](../observability.md#p1-crates-and-modules) names the bot's
  report and run modules but no module that wires the writer into the client DLL (candidates:
  `crates/core/client/src/frame.rs`, which [M4-015](M4-015-client-frame-and-queues.md) owns, or
  `crates/adapters/host/src/metrics.rs`, which owns the timing brackets). This issue picks one, or adds a
  module to `sixm-telemetry`'s list, and records the choice in the pull request rather than inventing a
  path in advance.
- The vertical component is reported separately and is not what the threshold is about: ground snapping
  dominates it ([observability.md §6.3](../observability.md#63-comparison-and-the-d1-thresholds)).
