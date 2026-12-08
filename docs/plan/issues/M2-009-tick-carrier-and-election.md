# Tick carrier and script-thread election

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: M
- Depends on: M1-003, M1-004, M2-005, M2-006, M0-001
- Budget: B7 (≤ 1 µs per carrier call)

## Context

`sixm-host::tick` detours the code of a carrier native and drives the client tick from the game's own
script thread ([ADR-0021](../decisions/0021-tick-without-fibers.md),
[game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick)). The fast path is fixed: pass the
negative-`argc` id probe through untouched (breaking it breaks the map, digest gotcha 13), claim the
tick with one compare-exchange, compare `GET_FRAME_COUNT`, run the election, release, and always call
the original. At most one SixM tick per game frame.

Election is the other half: many ped and entity flags are keyed by the script thread id, so SixM
picks one thread and never moves (60-frame window, most frames wins, tie to the lowest id, re-elect
after 90 frames without the elected thread,
[game-adapter.md §10.1](../game-adapter.md#101-election)). M1-003 counted carrier calls per frame and
measured the fast path; this issue is the production shape, and both numbers go in the build data
`[tick]` block as `ElectionConfig`, never as constants in `sixm-host`.

## Scope

- `crates/adapters/host/src/tick.rs`: `Carrier`, `ElectionConfig`, `TickStats`, `TickSink`, `start`,
  the detour body (id probe, claim, frame gate, election, release, original call).
- `crates/adapters/host/benches/tick_fast_path.rs`: the `tick_fast_path` benchmark.
- `crates/adapters/gta6/src/natives.rs`: build the `Carrier` value (handler address, `is_id_probe`,
  `frame`, `thread`, `elect`) so no id crosses into `sixm-host`.

## Out of scope

- The batch that runs inside the tick: M2-010.
- The `FrameCost` brackets and the histograms: M2-019.
- A second carrier for menus or loading screens: a `[tick]` data edit if M1-003 says one is needed
  ([game-adapter.md §7 spike table](../game-adapter.md#7-spike-dependencies)).
- Any OS fiber ([ADR-0021](../decisions/0021-tick-without-fibers.md)).

## Acceptance criteria

- `cargo bench -p sixm-host --bench tick_fast_path` reports `tick_fast_path` ≤ 1 µs per carrier call
  (B7), with the measured number written into
  [ADR-0021](../decisions/0021-tick-without-fibers.md) and
  [performance.md](../performance.md#budgets).
- `cargo test -p sixm-host` includes the unit election tests of
  [game-adapter.md §6](../game-adapter.md#6-tests) over scripted `(frame, thread)` sequences:
  `elects_after_60_frames`, `most_frames_wins`, `tie_goes_to_the_lowest_thread_id`,
  `re_elects_after_90_lost_frames`, `thread_id_at_or_below_zero_is_never_elected`,
  `nested_call_falls_through_to_the_original`.
- `cargo test -p sixm-host` includes `second_carrier_call_in_the_same_frame_does_not_tick` and
  `id_probe_context_calls_the_original_untouched` (the probe predicate is the only code that reads the
  context).
- In game, the client ticks at about 60 Hz on larp with the carrier named in build data; menus and
  loading screens behave as M1-003 recorded and the behaviour is written into
  [game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick).
- In game, `sixm_client_carrier_cost_ns` p99 ≤ 1000 ns
  ([observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)).
- A frozen frame count for 120 frames logs `carrier silent` once and returns `CarrierSilent`
  ([game-adapter.md flow 4.4](../game-adapter.md#4-flows)).

## Notes / references

- `TickStats.elected = false` is a published state, not a stall: the client logic and the counters
  must treat an election window as normal
  ([game-adapter.md §10.1](../game-adapter.md#101-election)).
- Work-order row 14 ("tick module in final shape: budget, ordered queues, `TickStats`, in-game
  counters") is split: the carrier, the gate, the election and `TickStats` land here, the budget, the
  ordered queues and the counters in M2-010 and M2-019. Each row is counted once, in M2-010.
- Open question ([game-adapter.md OQ7](../game-adapter.md#open-questions)): the rate inside menus is
  M1-003's answer; a different carrier is a data change, no code change.
- Decision refs: [ADR-0021](../decisions/0021-tick-without-fibers.md), [ADR-0023](../decisions/0023-detours.md),
  D15, digest gotcha 13.
