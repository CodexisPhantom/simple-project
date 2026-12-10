# Join and leave: spawn and despawn remote players

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, area/client, type/feature, platform/windows
- Size: M
- Depends on: M1-005, M2-012, M3-004, M4-001, M4-006, M4-016
- Budget: B1 (<= 1 ms CPU added to the game thread)

## Context

D1 says a join or leave is visible to others within 2 s, and that this is the riskiest budget in the MVP:
handshake <= 100 ms + an async spawn through the create natives <= 1.5 s + the first snapshot <= 50 ms
([§3](../networking.md#3-handshake-and-sessions)). The second term belongs to the game: GTA VI has no
plain `CREATE_PED`, entities come from async natives that need a task token bound to the calling script
program, and the task must stay pinned until it completes
([game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines),
`third_party/vicehook/docs/SPAWNING.md:14-40`).

So this issue is the client's entity table and its visibility rules, on top of the spawn machine of
M2-012: a remote ped exists as a placeholder until the create completes, and a leave deletes it
deterministically instead of leaving a ghost.

Work-order coverage: [networking.md](../networking.md#5-work-order) rows 18 and 21.

## Scope

- `crates/core/client/src/connect.rs`: the `ConnectState` machine over `sixm-net`, `Reject` codes mapped
  to `ConnectError` variants with the readable message of
  [§11](../networking.md#11-protocol-version-and-compatibility).
- `crates/core/client/src/session.rs`: `JoinedSession`, server parameters from `Welcome`, and the
  handover of the first full snapshot.
- `crates/core/client/src/entity.rs`: the `RemoteEntity` table, the per-session handle map, spawn and
  despawn through `sixm-game-api`, the placeholder until a spawn completes, and the mapping between a
  snapshot handle and an entity. Spawn input is `EntitySpawned { entity, kind, model }`
  ([§7.6](../networking.md#76-entity-creation-server-authoritative-spawn), [M4-016](M4-016-server-entity-creation-and-spawned-message.md)):
  it arrives on interest entry before the first snapshot record, names the model from build data, and
  is validated against the client's `[models]` before any spawn is requested. A snapshot record with
  no preceding `EntitySpawned` is dropped and counted, never spawned by guessing.
- `crates/core/client/src/ownership.rs`: the client's view of who owns what (the seat and revocation
  half is [M4-008](M4-008-vehicle-seats-driver-passenger.md)).
- Join, leave, `EntityExit` and the 60-unseen-snapshot safety net
  ([§8](../networking.md#8-interest-management-r4) last paragraph,
  [§4 flows](../networking.md#4-flows) "Disconnect and rejoin").
- Rejoin inside and outside the 30 s server window, from the client's point of view.
- `sixm_client_spawn_latency_ms` and `sixm_client_spawn_pins_in_flight` are read here from
  `sixm-gta6`'s pin ledger (written in M2-012) so the join budget is visible.

## Out of scope

- The spawn state machine, the late-pin list and the pin ledger themselves: M2-012 and
  `crates/adapters/gta6/src/spawn.rs`.
- The server side of a disconnect, the 30 s session record and the ownership changes: the ownership
  half is [M4-003](M4-003-ownership-transfer-take-back.md); the world rows are
  [M4-013](M4-013-world-columns-and-grid.md).
- Which entities a client should have received: [M4-005](M4-005-interest-management-v1.md).
- The per-frame order of operations and the queues: [M4-015](M4-015-client-frame-and-queues.md).
- A visible join banner or UI of any kind: M7.

## Acceptance criteria

- `cargo test -p sixm-client connect_states` covers admission with `Welcome` parameters (rates, N,
  `interp_delay_ms`, datagram cap), and each `Reject` code (`0x10` protocol, `0x11` capacity, `0x12`
  build, `0x13` auth, `0x14` banned) mapping to a distinct `ConnectError` carrying the server message.
- `cargo test -p sixm-client entity_table` covers the handle map: a remote ped is created once per
  handle, `EntityExit` despawns exactly one entity, and a handle reused by another entity after an exit
  produces a despawn then a spawn, never a silent re-point.
- `cargo test -p sixm-client entity_spawned` covers §7.6 on the client: `EntitySpawned` for a vehicle
  spawns that model (build-data validated) before its first snapshot record applies a transform; an
  unknown model id and a snapshot record with no `EntitySpawned` are both refused — `SpawnFailed`
  reported, record dropped, excluded from interest for 10 s — with no substitute model ever spawned.
- Join visible within 2 s: `sixm-bot --scenario join_leave` writes `own_spawn_done` for the joiner and
  `join_visible` for an observer, and the ticks differ by <= 60 (2 s at 30 Hz), the check
  [observability.md §6.2](../observability.md#62-file-format) makes computable.
- Leave visible within 2 s: after a disconnect the observer logs `leave_visible` within 60 ticks and the
  entity is gone from its table.
- The spawn appears only when `sixm-game-api` reports the entity created (`Done` in
  [§14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines)); no transform is written to
  a placeholder, and `sixm_client_spawn_latency_ms` p99 <= 2000 ms over a 20-cycle run.
- A create that never completes is handled: the client retries once, reports `SpawnFailed` on the control
  stream, and the entity is not retried for 10 s ([§4 flows](../networking.md#4-flows) "Spawn a remote
  player" item 6). A leaked pin increments `sixm_client_spawn_pins_leaked_total`, which must stay 0 over
  the 20-cycle run (Q12, `third_party/vicehook/docs/SPAWNING.md:118-120`).
- The safety net works: a client that never receives `EntityExit` drops the entity after 60 unseen
  snapshots (3 s), asserted with a synthetic snapshot stream.
- Rejoin: inside 30 s the ped returns where it stood (matching position within the D1 foot threshold);
  outside 30 s it is a new entity with a new generation. 20 cycles in one run.
- Frame cost stays inside B1 with remote entities present: the bench
  `crates/core/client/benches/client_frame_80_entities.rs::client_frame_80_entities` <= 1 ms with 80 table
  entries (bench owned by [M4-015](M4-015-client-frame-and-queues.md); this issue keeps the per-entity
  driver inside it).

## Notes / references

- R2 in [risks.md](../risks.md); ADR-0021 (no fibers) and the 4-spawns-per-tick rate limit that protects
  the pin table ([game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines)).
- Open question 3 of [networking.md](../networking.md#open-questions): is the async spawn fast enough for
  the D1 2 s budget, and does its latency grow with concurrent spawns? Spike 5 (M1-005) and M2 answer the
  first half; if the answer is bad, a placeholder actor covers the gap until the real ped exists and the
  join budget is argued with M4 numbers instead. This issue is where that decision is executed.
- The plan names no module for the client's own position-log wiring; for the join events this issue emits
  `own_spawn_done` / `join_visible` records through `sixm_telemetry::position_log` as
  [M4-009](M4-009-position-log-wiring.md) wires it, so the ordering is M4-007 then M4-009 for the events.
