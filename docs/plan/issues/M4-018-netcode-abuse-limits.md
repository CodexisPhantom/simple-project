# Netcode abuse limits: floods, replay, direction and spam budgets

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/net, area/security, type/feature
- Size: M
- Depends on: M3-003, M3-004, M4-003, M4-004
- Budget: B5 (<= 16.6 ms CPU per tick — dropping is O(1)), B8 (0 allocations per tick)

## Context

The transport and validation rules had the pieces (monotonic tick, ownership check, control stream)
but no stated budgets for the abuses between them: datagram floods per connection, control-message
spam (`SeatRequest` loops), replayed old `StateUpdate`s inside a fresh QUIC packet, wrong-direction
control messages, and future ticks. The policy is [networking.md §2.4](../networking.md#24-transport-abuse-limits),
§7.3 (future-tick row) and §7.8 (direction allowlist); the QUIC/handshake halves are M3-003/M3-004/
M3-005. This issue is the simulation-side enforcement and its counters.

## Scope

- `crates/core/net/src/datagram.rs` / `stream.rs`: per-connection datagram token bucket
  (150/s sustained, burst 300, *initial*) ahead of decode, bounded per-connection receive queue
  (1 024, drop-oldest `StateUpdate` on full), control frame cap already in `sixm-proto::limits`
  (M3-001) enforced before decode.
- `crates/core/sync/src/validate.rs` + control dispatch: future-tick and input-tick monotonicity
  (§7.3), the §7.8 direction allowlist for `ControlMessage` (wrong side: drop, count, no reply),
  per-connection control buckets (`SeatRequest`/`SeatRelease` 4/s burst 8, `SpawnFailed` 1/s burst 2;
  tokens shared with `EntityCreateRequest` per M4-016).
- Violation accounting: flood/spam/replay drops feed the same counter family as §7.3 validation
  rejects (`sixm_server_validation_rejects_total` and `sixm_server_datagrams_dropped_total`, the
  dropped-datagram counter named in [observability.md §5.3](../observability.md#53-server-counters)),
  with the existing 20-rejections-in-60-s disconnect as the terminal behaviour. Counters named
  here for M4-011 to surface.

## Out of scope

- QUIC address validation, half-open stubs, handshake timeout: M3-003, M3-004, M3-005.
- Event/state-bag rate limits: `sixm-security` (M6), [security.md §5.1](../security.md#51-events).
- Anti-cheat beyond these bounds: Later ([ADR-0030](../decisions/0030-no-combat-sync-v1.md) scope note, L3).

## Acceptance criteria

- `cargo test -p sixm-sync datagram_bucket` walks the token-bucket arithmetic at the boundaries:
  30 Hz legitimate traffic never drops; a 1 000 datagram burst admits at most the burst allowance and
  drops the rest counted, with the tick bench unchanged (drop path is O(1)).
- `cargo test -p sixm-sync replay_and_future`: a captured `StateUpdate` re-sent in a fresh packet is
  dropped by the monotonic-tick row; a tick 31+ ahead of the server is dropped as future (30 is
  allowed); a decreasing input tick is dropped.
- `cargo test -p sixm-sync direction_allowlist`: every server-only `ControlMessage` sent by a client
  (`SeatGranted`, `Environment`, `TimeSync`, `EntitySpawned`, …) is dropped and counted with no
  state change and no reply; `SeatRequest` spam past 4/s is dropped without a `SeatDenied` reply and
  increments the violation counter toward the §7.3 disconnect.
- `sixm-bot` cheating scenario extended: a flood bot and a replay bot run against a normal bot for
  5 minutes at 1 % loss; the normal bot's updates are never dropped by someone else's flood, the
  server tick p99 stays <= 16 600 µs (B5), and the flood bot disconnects at the threshold.
- `cargo test -p sixm-sync --release no_alloc` reports 0 allocations per tick for the drop paths: B8.

## Notes / references

- [networking.md §2.4](../networking.md#24-transport-abuse-limits) owns the numbers and their
  derivations; every value there is *initial, tune in M3/M9* and this issue records measured
  legitimate rates from the D1 trace if a bucket misfires.
- A refused message gets no reply (oracle rule, security.md §5.1); `SeatDenied` is still sent for an
  in-bucket request the server evaluates and denies on the merits.
