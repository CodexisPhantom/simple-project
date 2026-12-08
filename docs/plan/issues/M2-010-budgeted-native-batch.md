# Time-budgeted native batch on the client tick

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: M
- Depends on: M2-009, M2-007, M1-003, M1-004
- Budget: B1 (≤ 1 ms per frame; 500 µs for the batch, initial)

## Context

The carrier runs *on* the game's script thread, so SixM's time is the game's time
([ADR-0021](../decisions/0021-tick-without-fibers.md)). The batch therefore has a hard time budget,
an item that does not fit waits one frame, and the order inside a frame is fixed: state reads, then
spawn and delete polls, then deletes (critical), so a busy spawn never starves snapshot reads
([game-adapter.md §10](../game-adapter.md#10-script-thread-and-tick)). `call_budget_us` = 500 of the
1 ms D15 budget is a build-data value, not a constant.

This is the issue that makes the budget a property of the code rather than a hope: the sink loop
checks the clock between items and leaves the queue intact when it stops.

## Scope

- `crates/adapters/host/src/tick.rs`: the batch loop under the budget, the three ordered queues
  (state reads, spawn/delete polls, deletes), `TickStats.spent`, and the drop-and-defer behaviour.
- `crates/adapters/gta6/src/lib.rs` and the `Game` implementation: enqueue state reads and spawn steps
  into the sink in the fixed order.
- `crates/adapters/gta6/src/config.rs`: `call_budget_us` read from build data `[invoker]`.

## Out of scope

- The bracket and histogram that prove the budget in game: M2-019.
- Per-item priorities beyond the fixed three-queue order.
- The server tick: [networking.md](../networking.md) and M3-006.

## Acceptance criteria

- `cargo test -p sixm-host` includes `batch_stops_when_the_budget_is_spent` (a fake clock and a sink
  whose items each consume the remainder), `deferred_items_run_on_the_next_tick`, and
  `queue_order_is_state_reads_then_polls_then_deletes` (a recording sink asserts the call order).
- `cargo test -p sixm-host` includes `budget_is_read_from_data_not_hardcoded` (a `call_budget_us` of 0
  runs no item) and `spent_is_reported_in_tick_stats`.
- In game, the client holds `sixm_client_tick_cost_us` p99 ≤ 600 µs and
  `sixm_client_frame_cost_us` p99 ≤ 1000 µs over a 60 s session
  ([observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)),
  recorded as an M2 entry in [game-adapter.md §6](../game-adapter.md#6-tests).
- The per-call cost of a batch item is `cargo bench -p sixm-gta6 --bench invoker_call`, criterion
  group `batch_32_calls`, inside B1: 25 calls per frame at ≤ 20 µs each is what the 500 µs buys
  ([game-adapter.md §9](../game-adapter.md#9-invoker)).
- A queue that stays non-empty for 60 consecutive frames logs one warning naming the queue, so a
  permanently over-budget client is visible instead of silent.

## Notes / references

- No dedicated batch criterion bench exists in the plan's bench tree
  ([game-adapter.md §1](../game-adapter.md#1-crates-and-modules)); the per-call cost is measured by the
  `batch_32_calls` group added to `invoker_call.rs`, and the batch as a whole by the in-game
  `sixm_client_tick_cost_us` histogram. Owner's call whether that group belongs in a separate bench
  file.
- The 500 µs and the 25-call estimate are *initial, tune in M2*
  ([game-adapter.md §9](../game-adapter.md#9-invoker), [§10](../game-adapter.md#10-script-thread-and-tick));
  the tuned values are build data and the split of
  [architecture.md "One client frame"](../architecture.md#one-client-frame) is edited to match.
- Deletes are in their own queue because an entity that survives a delete is a leak the D1 test
  catches (Q12); a starved delete queue would show up as a pin leak, not as a slow frame.
- Decision refs: [ADR-0021](../decisions/0021-tick-without-fibers.md), D15.
