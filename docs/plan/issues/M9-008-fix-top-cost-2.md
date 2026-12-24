# Fix top cost #2

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/server, area/performance, type/feature, status/provisional
- Size: M
- Depends on: M9-003, M9-004, M9-007
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client), B8 (0 allocations per tick)

## Context

Second of the three fixes [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
step 5 asks for. M9-004's report ranks the costs at the breaking step; M9-007 takes row 1, this issue takes
row 2, M9-009 takes row 3. The ranking is re-read after M9-007, because removing the most expensive step
usually promotes the next one.

Like M9-007, the code path is not nameable in advance: the report decides. What is fixed here is the input,
the single-cost limit and the re-measured proof.

## Scope

- Re-read the M9-004 report after M9-007 lands, and copy its new row 2 into this issue's Notes before
  writing code: span, share of tick, module and function.
- Fix that one cost, with the same preference order as M9-007: remove work, reuse, then layout, then
  algorithm. If row 2 turns out to be a bandwidth cost rather than a CPU cost — the report carries both, B6
  is measured per client — say so and treat the acceptance criteria's B6 clause as the primary one.
- Keep the fix in the crate the report names; no wire-format change, no protocol version bump.
- Re-run M9-003 with identical flags and record the new step table beside the previous one, and beside the
  table M9-007 produced, so the two fixes' effect is separable.
- Keep the guarding bench at or below budget and extend it if the report's cost appears at a size the bench
  does not cover.

## Out of scope

- Rows 1 and 3: M9-007 and M9-009.
- The published document: M9-006.
- Anything the first fix already touched, unless the report still names it, in which case say so explicitly
  and coordinate with M9-007's pull request rather than reopening it silently.
- Client-side costs: B1 and B2 are measured on the client and M9 is the server measurement.

## Acceptance criteria

- Two runs with identical flags show the effect: the fixed span's share of the tick at least halves, or the
  budget that broke at that step stops breaking. Numbers in the Notes.
- The breaking player count does not fall, stated as previous last-good step against new last-good step, and
  the combined effect of M9-007 and this issue is visible in the same units.
- If the cost was bandwidth, the per-client figure lands under B6 with the ceiling of M9-002 applied, and the
  server egress figure in [../networking.md#103-64-and-128-players](../networking.md#103-64-and-128-players)
  is updated or explicitly left with its measured value.
- The bench that guards the touched module stays inside its budget: `world_tick_empty` (<= 50 µs),
  `snapshot_build_128` (<= 1.5 ms), `interest_select_2048` (<= 50 µs), `grid_nearest_64` (<= 50 µs), or
  whichever of [../networking.md#6-tests](../networking.md#6-tests) is the right one for that module — named
  in the issue, not left implicit.
- `sixm_server_tick_us` p99 at the last-good step stays under 16.6 ms and `sixm_server_tick_overruns_total`
  stays 0 across the run.
- B8 holds after the change, proven by the counting-allocator run of M9-011 over 10 000 ticks at 128 bots.
- Golden tests of the touched module pass unchanged; any test edited is named with its reason.

## Notes / references

- **Result, 2026-12-24.** Row 2 of the report: Interest, 2.60 ms of a tick of 13.35 at 896 players (19%): `sixm_sync::interest::InterestSet::select` and
  `sixm_world::SpatialGrid::nearest_where`. Now 1.03 ms
  ([scaling.md](../scaling.md#the-three-top-costs-before-and-after)).
- Spikes that can change this issue: M1-005 and M1-006, for the same reasons as M9-007 — N per build decides
  snapshot size and therefore both the record count and the per-client bytes, and the transport choice
  decides what the send path costs.
- Open question, by design: the module this issue touches. Candidates are the tick steps of
  [../architecture.md#one-server-tick](../architecture.md#one-server-tick); the report picks one, and the
  choice is recorded in the Notes before any code.
- Ordering: starts only after M9-007 closes, because the ranking moves. A fix aimed at a stale row 2 is a
  fix for a cost that may already be gone.
- Related: ADR-0015, ADR-0016,
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process).
