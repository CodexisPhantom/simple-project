# Client frame, SPSC queues and echo reconciliation

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, area/client, type/feature
- Size: M
- Depends on: M4-006, M4-007, M3-001
- Budget: B1 (<= 1 ms CPU added to the game thread)

## Context

[architecture.md](../architecture.md#one-client-frame) splits the 1 ms game-thread budget into numbered
steps; this issue is the one call per frame that runs them and the two lock-free queues it talks through
(D16: client threads talk through SPSC queues). The net thread owns quinn and the decode; the game thread
never blocks on it, and nothing in this path allocates in steady state.

The second half is echo reconciliation: the server's authoritative state of the entities a client owns
arrives on the 30 Hz echo, the client compares it with what it simulated, and a correction is applied once
so a disagreement does not persist as a growing offset. Without it the D1 position comparison fails on the
owner's side, no matter how good the wire is.

Work-order coverage: [networking.md](../networking.md#5-work-order) row 19.

## Scope

- `crates/core/client/src/frame.rs`: `ClientFrame::new`, `advance`, `on_datagram`, `on_control` — one call
  per game frame, running the steps of [architecture.md](../architecture.md#one-client-frame) 2 to 6 in
  order, returning `FrameStats`.
- `crates/core/client/src/queue.rs`: the SPSC queues between the net thread and the game thread, with a
  drop-oldest policy and a counter when a queue is full, and no allocation after construction.
- Echo reconciliation: the `Echo` header's ack of the last input sequence
  ([§5.2](../networking.md#52-datagram-headers)) plus the server state for the client's own entities,
  compared against the simulated state, with a correction applied on the frame it arrives.
- `crates/core/client/src/session.rs`: the `StateUpdate` built per tick — tick, ack window of the last 8
  snapshot sequences, the `InputFrame` of 92 bits — and the rates from `Welcome`.
- The `FrameStats` that [M4-011](M4-011-client-counters.md) turns into counters.

## Out of scope

- The interpolation buffer, the clock and the per-entity driver:
  [M4-006](M4-006-interpolation-remote-entity-driver.md).
- The entity table, spawn and despawn: [M4-007](M4-007-join-leave-spawn-despawn.md).
- Reading local player state through `sixm-game-api`: M2-011, `crates/adapters/gta6/src/player.rs`.
- The script step (0.30 ms) and the UI outbound step: M6 and M7.
- The transport and its receive path: M3-003.

## Acceptance criteria

- `crates/core/client/benches/client_frame_80_entities.rs::client_frame_80_entities` <= 1 ms with 80 remote
  entities and a fake game, which is the criterion benchmark for B1 and the bench
  [networking.md §6 row 19](../networking.md#6-tests) names.
- The step split is measured, not assumed: a test asserts `FrameStats` reports each step's duration, and the
  pull request quotes the measured split against the 0.05 / 0.10 / 0.40 / 0.10 ms targets of
  [architecture.md](../architecture.md#one-client-frame).
- `cargo test -p sixm-client echo_reconciliation` injects a server state 0.4 m away from the simulated one
  and asserts exactly one correction on the next frame, and that the display offset afterwards is zero.
- `cargo test -p sixm-client queue_full_drops_oldest` fills a queue with a stalled consumer, asserts the
  oldest datagram is dropped, the counter increments, and `advance` returns without blocking (a stalled
  producer must not stall the game thread either).
- `cargo test -p sixm-client update_at_30hz` asserts one `StateUpdate` per tick carrying the ack window of
  the last 8 snapshot sequences and a 92-bit input frame, matching
  [§5.2](../networking.md#52-datagram-headers) and [§4](../networking.md#4-tick-and-snapshot-rates).
- `cargo test -p sixm-client --release no_alloc` reports 0 allocations per frame in steady state over 300
  frames: the client half of the no-allocation rule.
- `cargo xtask lints` stays green: every time read on this path goes through `sixm_telemetry::clock::Clock`,
  which is also what makes a recorded replay deterministic
  ([observability.md §7.5](../observability.md#75-replay-and-determinism)).
- A 60 s `sixm-bot` run with the frame in place prints `FrameStats` in the bot log and no frame exceeds
  1 ms at 8 participants.

## Notes / references

- [ADR-0021](../decisions/0021-tick-without-fibers.md) (the carrier fast path is outside this budget),
  [ADR-0015](../decisions/0015-performance-budgets.md) (B1), [ADR-0016](../decisions/0016-base-stack.md)
  (SPSC queues, simulation never inside async tasks).
- Ordering with [M4-006](M4-006-interpolation-remote-entity-driver.md) and
  [M4-007](M4-007-join-leave-spawn-despawn.md): this issue owns the frame's order and its queues, those two
  own what happens inside step 4. Land this one last among the three, or on a stub, so the split in the
  budget stays attributable.
- Open question 10 of [networking.md](../networking.md#open-questions): does the 30 Hz echo really help
  reconciliation compared with 20 Hz? The rubber-banding measurement taken here (correction size and rate)
  plus [M4-010](M4-010-bot-recording-and-replay.md)'s replay is the evidence; dropping the echo to 20 Hz
  would save 0.4 KB/s upstream per client.
- M6 adds the script step of 0.30 ms to this frame; the reserve of 0.10 ms shrinks then, not now.
