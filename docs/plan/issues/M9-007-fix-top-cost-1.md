# Fix top cost #1

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/server, area/performance, type/feature, status/provisional
- Size: M
- Depends on: M9-003, M9-004
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick)

## Context

[../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
step 5 is "profile the top three costs at the breaking step, fix, repeat". M9-004 produces the ranked
report; M9-007, M9-008 and M9-009 each take one row of it, highest first. This issue is row 1.

The scope cannot name a code path in advance: by construction nobody knows which step of the server tick is
the most expensive at 128 players until the report exists. What the issue fixes is the input (the report),
the limit (one cost), and the proof (a re-measured curve). Naming a path here would be a guess dressed up as
a plan, and the plan's own rule is that unknowns are open questions, not facts.

## Scope

- Read the M9-004 report at the breaking step and copy its row 1 into this issue's Notes before writing any
  code: the span, its share of the tick, and the module and function the profile attributes it to.
- Fix that one cost. Allowed fixes, in order of preference: remove the work, reuse a buffer, change the data
  layout, then change the algorithm. Not allowed: a faster micro-optimisation that leaves the work in place
  and does not move the p99.
- Keep the fix inside the crate the report names. A fix that needs a wire-format change stops and proposes a
  protocol version bump instead of making one — control messages are pinned to the protocol version
  ([../networking.md#11-protocol-version-and-compatibility](../networking.md#11-protocol-version-and-compatibility)).
- Re-run the M9-003 step-up with the same flags, recordings and hardware profile, and record the new step
  table next to the old one.
- Leave the bench that guards the fixed path at or below its budget, and add a case to it if the report's
  cost only appears at a size the bench does not cover.
- Hand row 2 and row 3 of the report to M9-008 and M9-009 unchanged, or state in their Notes that the
  ranking shifted after this fix, with the new report attached.

## Out of scope

- The other two costs: M9-008 and M9-009.
- The published document. M9-006 writes it; this issue only produces the before-and-after step tables.
- Allocator choice: M9-005.
- Any change to the client, the launcher or the wire format.
- A general optimisation sweep of the module involved. One cost, measured before and after.

## Acceptance criteria

- The re-measured step-up curve shows the cost gone: at the previous breaking step, the fixed span's share
  of the tick drops by at least half, or the step repeats without the budget that broke it breaking again —
  both numbers in the issue's Notes, taken from two runs with identical flags.
- The breaking player count does not fall, and is stated: previous last-good step, new last-good step.
- Every bench that guards the touched module stays inside its budget, named explicitly: the candidates are
  `world_tick_empty` (<= 50 µs) in `crates/core/world/benches/`, `snapshot_build_128` (<= 1.5 ms) in
  `crates/core/sync/benches/`, `interest_select_2048` and `grid_nearest_64` (<= 50 µs each), and
  `validate_update` (<= 200 ns), the last three in [../networking.md#6-tests](../networking.md#6-tests).
- `sixm_server_tick_us` p99 at the last-good step stays under 16.6 ms and the tick overrun counter stays 0
  over the run ([../observability.md#53-server-counters](../observability.md#53-server-counters)).
- B8 holds: the counting-allocator run of M9-011 reports 0 allocations per tick in the steady state after the
  change, or a stated reduction if the fix was on a path that still allocates at low frequency.
- No behaviour change is smuggled in: the golden tests of the touched module pass unchanged, and any test
  that had to change is named in the pull request with the reason.

## Notes / references

- **Result, 2026-12-24.** Row 1 of the report: Snapshots, 9.01 ms of a tick of 13.35 at 896 players (67%): `sixm_sync::players::Players::send`, with
  `sixm_sync::snapshot` and `sixm_sync::baseline`. Now 2.10 ms
  ([scaling.md](../scaling.md#the-three-top-costs-before-and-after)).
- Spikes that can change this issue: M1-005 and M1-006. The report may name a cost whose constant comes from
  either — N per build decides how many records a snapshot holds, and the transport decision (direct QUIC or
  the launcher relay) decides what the send path costs. Neither changes the method, both change which row is
  number one.
- Open question, by design: the module and function this issue touches. [../architecture.md#one-server-tick](../architecture.md#one-server-tick)
  lists the candidate steps (validate, apply, events, scripts, ownership, interest, deltas, encode), and the
  report picks one. Recording the answer in the Notes before coding is part of the acceptance criteria, so
  the issue history shows the choice was measured.
- Arithmetic that bounds the work: the tick has 16.6 ms of B5. A cost worth fixing at the breaking step is
  one over roughly 10% of it, i.e. over 1.6 ms per tick at 30 Hz. Anything under that is noise next to the
  three rows and belongs in a later issue.
- Sequencing: the three fix issues are strictly ordered because fixing row 1 changes the ranking; running
  them in parallel produces three patches for the same hot spot and no attributable number.
- Related: ADR-0015 (a regression fails review), ADR-0016 (no allocation in hot loops),
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process).
