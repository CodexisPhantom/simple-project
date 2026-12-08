# Spike 3: tick carrier detour and script-thread election

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-host, type/spike, platform/windows
- Size: M
- Depends on: M1-001, M1-002
- Budget: B7 (≤ 1 µs per carrier call), B1 (≤ 1 ms per frame)

## Context

SixM gets its per-frame entry by detouring the code of a game native that nearly every script calls
each frame, then gating on `GET_FRAME_COUNT` and electing one script thread
([game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick),
[ADR-0021](../decisions/0021-tick-without-fibers.md)). Both halves are assumptions: that the detour
holds on stable through `retour::RawDetour`, and that the carrier fires at the rate the plan budgets
for. Election exists because ped and entity flags are keyed by script thread id, so a flag set on one
thread cannot be cleared from another (`third_party/vicehook/src/core.cpp:332-344`).

Three numbers decide how the whole client budget is read: carrier calls per frame, fast-path cost, and
whether the carrier is silent in menus, pause and loading screens. If it is silent there, SixM is
simply not ticking while the game is paused, which is acceptable, but the plan must say so.

## Scope

- `crates/adapters/host/src/tick.rs`: the `Carrier` contract (handler address plus `is_id_probe`,
  `frame`, `thread`, `ElectionConfig`) from build data, the negative-`argc` id-probe pass-through, the
  atomic tick claim, the frame gate, election (60 frame window, 90 frame loss threshold, tie to the
  lowest id), re-election logging, and `TickStats.elected`.
- `crates/adapters/host/src/detour.rs`: `RawDetour` install on the carrier handler, the trampoline in a
  `OnceLock`, and re-pointing the native map entry at the trampoline so SixM's own calls skip the
  detour.
- `crates/adapters/host/src/metrics.rs`: `FrameCost` `QueryPerformanceCounter` brackets around the
  carrier body and a carrier-calls-per-frame counter (the observability P5 row 9 brackets, spike half
  only).
- `crates/adapters/gta6/src/natives.rs`: `Carrier` construction from build data so no native id leaves
  the adapter (layering rule 2).
- `crates/adapters/host/benches/tick_fast_path.rs`: the criterion bench of the fast-path logic.
- A temporary in-game counter line every 10 s: calls per frame (mean, p99, max), fast-path cost p50/p99,
  elected thread id, distinct threads seen.

## Out of scope

- The frame histogram, the dev overlay and the 1 s windows the client core consumes:
  [M2-010](../milestones.md#m2--game-api--gta-vi-adapter-1021) wiring; this spike produces the brackets
  and the counters only.
- The time-budgeted native batch contents: the batch is empty here except for the two natives the
  measurement itself needs.
- Any change to a game script or to the layer.

## Acceptance criteria

- `cargo bench -p sixm-host --bench tick_fast_path` reports the fast-path logic cost and the result is
  recorded in [performance.md B7](../performance.md#budgets) next to the `≤ 1 µs per carrier call`
  initial value, which is either confirmed or replaced by the measurement.
- In-game: the 10 s line reports **carrier calls per frame** (mean, p99, max) on a normal frame, in a
  menu, while paused and on a loading screen; all four readings are written into
  [game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick) with the tick rate they imply.
- In-game: election completes once, the elected thread id stays constant for 10 minutes, and a forced
  loss (kill the elected script thread's program if the build allows, else reason from the counters)
  re-elects within 90 frames; both events appear in the log with the old and new thread id.
- In-game: the measured per-frame carrier overhead, computed as calls per frame × fast-path cost, is
  within B1 and stated in the §10 result; a reading above 1 ms falsifies ADR-0021's fast path and is
  written into it.
- `cargo test -p sixm-host` includes `tick::tests::id_probe_passes_through` and
  `tick::tests::election_window_and_tie_break`, driving a scripted `(frame, thread)` sequence with no
  game ([§6 Tests](../game-adapter.md#6-tests)).
- Written result: a "Spike 3 result" subsection in [game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick)
  carrying the four call-per-frame readings, the fast-path figure against B7, and the elected-thread
  behaviour; the same numbers in [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  as the counter definitions; and [ADR-0021](../decisions/0021-tick-without-fibers.md) plus
  [ADR-0023](../decisions/0023-detours.md) confirmed or amended in their Status lines. Answers Q7 and the
  detour half of Q14 of [answers-A.md](../../bootstrap/answers-A.md), and open question 7 of
  [game-adapter.md](../game-adapter.md#open-questions).

## Notes / references

- If the carrier is rarely called or silent where SixM needs it, the fix is a different native name in
  the `[tick]` block of build data, not code (§7 spike dependencies, row 1).
- Do not record per-frame tracing events for this measurement: the log hot path itself is budgeted at
  250 ns per event ([observability.md §2.4](../observability.md#24-the-game-thread-never-blocks-d15)).
  Counters only.
- Second consumer of the result: [scripting.md §4.5](../scripting.md#45-the-scheduler) derives the
  client script tick rate from the carrier's measured rate, and spikes 4, 5 and 10 all run inside the
  batch this spike proves.
- The election window values (60 / 90 frames) come from build data; if the spike finds a different
  cadence on 1.0.2.1, only `[tick] elect_frames` and `lost_frames` change.
