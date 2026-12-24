# Fix top cost #3

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/server, area/performance, type/feature, status/provisional
- Size: M
- Depends on: M9-003, M9-004, M9-008
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client), B8 (0 allocations per tick)

## Context

Third and last of the fixes of
[../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
step 5. After it, M9-006 publishes the curve and the milestone's exit criterion is met: "the top three costs
profiled and fixed once".

The three fix issues exist separately because a merged one would produce a single patch with no attributable
number, and because the ranking changes after each fix. This one starts from a report regenerated after
M9-007 and M9-008.

## Scope

- Re-read the M9-004 report after M9-008 lands and copy its new row 3 into this issue's Notes before writing
  code: span, share of tick, module and function.
- Fix that one cost with the preference order of M9-007: remove work, reuse a buffer, change the layout, then
  the algorithm. If the cost is in scripting — the event validator is the row
  [../scripting.md#7-spike-dependencies](../scripting.md#7-spike-dependencies) predicts will grow — the fix
  lands in `sixm-security::event` and the default event rate in
  [../scripting.md#101-net-events](../scripting.md#101-net-events) is lowered only with the measurement that
  justifies it.
- Re-run M9-003 with identical flags and record the third before-and-after step table.
- List the next three costs, unchanged, as input for whoever takes the next round after M9. They are not this
  issue's work, and they are what makes the curve's shape understandable.
- Hand the final tables to M9-006 for publication, in the units that document uses.

## Out of scope

- Rows 1 and 2: M9-007 and M9-008.
- Writing the publication: M9-006.
- A fourth round of fixes. Its input is this issue's list of the next three costs, and its home is a new
  issue after M9 closes.
- Any client-side or transport change: the transport decision is M9-010.

## Acceptance criteria

- Two runs with identical flags show the effect on the third cost: its share of the tick at least halves, or
  the budget that broke stops breaking. Numbers in the Notes.
- The breaking player count does not fall, stated against the pre-fix step, with the three fixes' combined
  effect as one before-and-after table.
- The bench guarding the touched module stays inside its budget, named from
  [../networking.md#6-tests](../networking.md#6-tests) or the tick benches of
  `crates/core/world/benches/` and `crates/core/sync/benches/`: `world_tick_empty` (<= 50 µs),
  `snapshot_build_128` (<= 1.5 ms), `interest_select_2048` (<= 50 µs), `grid_nearest_64` (<= 50 µs),
  `validate_update` (<= 200 ns).
- `sixm_server_tick_us` p99 at the last-good step stays under 16.6 ms and the tick overrun counter stays 0.
- B8 holds: the counting-allocator run of M9-011 reports 0 allocations per tick in the steady state.
- The issue ends with the ranked next three costs written into its Notes, each with a share of the tick, so
  the post-M9 issue can be cut without re-profiling from scratch.
- Golden tests of the touched module pass unchanged; any test edited is named with its reason.

## Notes / references

- **Result, 2026-12-24.** Row 3 of the report: Receiving, 1.00 ms of a tick of 13.35 at 896 players (7%): `Simulation::receive` in `apps/server/src/sim.rs`. Now
  0.61 ms. It did not halve, but the budget that broke at that step (B5) does not break any more
  ([scaling.md](../scaling.md#the-three-top-costs-before-and-after)).
- Spikes that can change this issue: M1-005 and M1-006. If the third cost is scripting, M1-010 (mlua in the
  DLL with the D5 sandbox, cost per call) is the relevant earlier number for the client side only — it does
  not change this server-side issue's method.
- Open question, by design: the module this issue touches. Candidates are the tick steps of
  [../architecture.md#one-server-tick](../architecture.md#one-server-tick) plus the scripting step owned by
  M6-013; the regenerated report picks one.
- Note for the reviewer: three fixes do not make a fast server, they make three costs provably gone. A curve
  that still stops at the same player count after all three is a legitimate result and is published as such,
  with the new bottleneck named — the exit criterion is about profiled and fixed costs, not about a target
  player number.
- Related: ADR-0015, ADR-0016,
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process),
  [../risks.md](../risks.md).
