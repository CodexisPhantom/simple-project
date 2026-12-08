# Step-up load test driver in `sixm-bot`

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/bot, area/observability, type/feature, status/provisional
- Size: M
- Depends on: M9-002, M4-005, M4-010, M0-008
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client)

## Context

[../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
defines the measurement M9 exists for: one documented hardware profile, `sixm-bot` instances replaying M4
movement recordings over a map with one routing bucket and a standard 5-resource set, adding 8 bots every
2 minutes until B5, B6 or the 8 GB server RAM ceiling breaks for 30 consecutive seconds. The last step
under all budgets is the number D6 promises to publish.

Nothing produces that run today. [../observability.md#p5-work-order](../observability.md#p5-work-order)
row 19 asks for the bot-side step-up with `summary.json` and a curve output, and
[../networking.md#5-work-order](../networking.md#5-work-order) row 24 asks for `sixm-bot::loadtest` with
the same semantics; both name `apps/bot/src/loadtest.rs`. M4-010 and the M3 recorder give the movement
recordings, M0-008 gives the metric snapshot and `summary.json`, M9-002 gives the bandwidth ceiling the
driver has to watch.

This issue builds the driver, not the publication: M9-006 writes the curve from the artifacts.

## Scope

- `crates/core/telemetry/src/loadtest.rs`: the step-up rule — start at 8 connections, add 8 every
  2 minutes, watch tick p99, per-client bandwidth and server RSS, break after 30 s over any of them,
  record the next step and the last good step, and define the `summary.json` schema.
- `apps/bot/src/loadtest.rs`: wiring only — open the connections from the recordings, feed every sample
  into `sixm_telemetry::loadtest`, and print what the rule decides.
- `apps/bot/src/scenario.rs`: fill out the `load_step` scenario the plan already names, using replayed
  movement from M4 recordings for the players and one routing bucket for all of them.
- `apps/bot/src/report.rs`: per-step `summary.json` on `sixm_telemetry::loadtest`'s schema (players,
  tick p50/p99/max, CPU per player per tick, bandwidth mean and p99 per client, server RSS, the standard
  5-resource set's share of the tick) and the `metrics.jsonl` lines it is computed from.
- `apps/bot/src/main.rs`: the flags that make a run reproducible and citable — hardware profile label,
  seed, recording set, step size and interval, the ceiling values it applies.
- Record the hardware profile in the run directory next to the artifacts, so a published number can be
  traced back to the machine it came from.
- Assert the failure mode on demand: a flag that forces an overload (for example a ceiling far below the
  measured bandwidth) so the break condition is testable without waiting for real scale.

## Out of scope

- `docs/plan/scaling.md` and the published comparison: M9-006.
- The profiling report of the breaking step: M9-004.
- Fixing whatever the run finds: M9-007 to M9-009.
- A conventional load generator for the central services (`sixm-services` heartbeat capacity is a
  different axis and its own open question).
- Multi-machine runs: the method prescribes one documented machine profile, and small servers on one box
  are what the curve is about.

## Acceptance criteria

- The `sixm-bot` test of
  [../observability.md#p6-tests-and-benches](../observability.md#p6-tests-and-benches) row 19 passes:
  `sixm-bot replay --connections 8` against a dev server authenticates every connection and `summary.json`
  reports `inexact` only when the recording was truncated.
- A scripted 3-step run (8, 16, 24 players) writes exactly three rows, one per step, with the columns
  listed in Scope, and exits 0.
- The break condition works: with the forced-overload flag the same run stops at the first step after the
  30 s window and exits non-zero, naming the budget that broke and the step it broke at.
- Bandwidth in the report matches the server's own view: for one step, the driver's per-client mean is
  within 5% of `sixm_server_net_tx_bytes_per_s` divided by connected clients.
- The standard resource set is visible in the numbers: `sixm_server_script_cpu_us_per_tick` is reported per
  step, so the 683 µs per tick that
  [../scripting.md#7-spike-dependencies](../scripting.md#7-spike-dependencies) predicts at 64 players is
  confirmed or corrected with a measurement.
- No allocation of the bot side is claimed as a server-side number: the report states which side each
  figure came from.

## Notes / references

- Spikes that can change this issue: M1-005 (per-build entity limits cap N, which sets snapshot size and
  therefore the player count at which B6 breaks) and M1-006 (if the DLL cannot reach a server directly,
  clients reach it through the launcher's loopback relay, and that relay does not exist on a bot, so the
  run would measure a different path than a real client — the driver would then have to run bots through
  the relay too, or the curve states that it measured the direct path).
- Size justification: the step-up loop is small; the work is the scenario fidelity (replayed movement, one
  bucket, resources loaded), the report schema and the reproducibility flags.
- Resolved in session C: [../architecture.md#conventions-inside-every-crate](../architecture.md#conventions-inside-every-crate)
  rule 6 holds — the break-condition arithmetic (which budget broke, 30 consecutive seconds, next step,
  last good step) and the `summary.json` schema live in `crates/core/telemetry/src/loadtest.rs`, and
  `apps/bot/src/loadtest.rs` only wires connections into it.
- Open question: how many distinct recordings the run needs. The method says "a mix of on-foot and
  in-vehicle players spread over the map"; M4-010 records what M4 exercised, which is a small area. Extra
  recordings are M4 scope, not this issue's, and the run states which ones it used.
- The 2-minute step interval is "initial": a shorter interval makes a run patient-hostile, longer makes a
  break hard to localize. Keep the flag.
- Related: ADR-0015, [../performance.md#how-each-budget-is-measured](../performance.md#how-each-budget-is-measured)
  (the B5 and B6 rows both name "`sixm-bot` step-up test" as their load test).
