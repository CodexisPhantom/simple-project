# Delete and move remote entities; enter and leave vehicles

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: S
- Depends on: M2-012, M2-011
- Budget: B1 (≤ 1 ms per frame)

## Context

The three operations an observer needs once an entity exists: move it, put its ped in a seat, delete
it. [game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines) fixes the
rules that make them safe. A ped inside a vehicle is not moved at all, the vehicle is. Boarding is one
`SET_PED_INTO_VEHICLE(ped, vehicle, seat)` with `-1` for the driver seat, after which the ped is
tracked by seat and not by position. Delete stops moving, waits out any in-flight create for that
entity, calls `DELETE_ENTITY`, confirms with `DOES_ENTITY_EXIST` for up to 60 frames, and an entity
that survives is logged and left alone, never deleted twice.

M4-008 wires the *observer protocol* (who reports a seat, when to stop repositioning); this issue is
the adapter capability underneath it, and it is half of the M2 exit's "spawns, moves and deletes a ped
and a vehicle".

## Scope

- `crates/adapters/gta6/src/entity.rs`: `Entity`, `Ped` and `Vehicle` implementations, including
  `set_position`, `set_heading`, `is_in_vehicle`, `vehicle`, `seat`, `put_in_vehicle`, `driver`,
  `occupant`, `seat_count`.
- `crates/adapters/gta6/src/world.rs`: `World::delete` and the in-flight create guard.
- `crates/adapters/gta6/src/spawn.rs`: the delete path's interaction with the pin ledger.

## Out of scope

- Which entity to move and where: interpolation, M4-006.
- Join and leave spawn/despawn decisions: M4-007.
- The observer's retry budget for an unknown vehicle handle as a *protocol*: the adapter returns the
  typed error, the retry policy is M4-008.

## Acceptance criteria

- In game, the debug command moves a spawned ped and a spawned vehicle to a new position and heading,
  and both visibly move; recorded as an M2 entry in
  [game-adapter.md §6](../game-adapter.md#6-tests).
- In game, a ped placed as driver and then as passenger sits in the named seat, and a ped inside a
  vehicle is not repositioned while the vehicle moves (one log line per skipped move).
- In game, deleting a ped and a vehicle removes both, `DOES_ENTITY_EXIST` confirms within 60 frames,
  and the pin ledger returns to zero for each.
- `cargo test -p sixm-gta6` includes `delete_waits_for_an_in_flight_create`, `delete_twice_is_refused`,
  `entity_surviving_the_poll_is_logged_and_not_retried`, `driver_seat_is_minus_one_seat`,
  and `ped_in_vehicle_is_not_moved`.
- `cargo test -p sixm-gta6` includes `delete_of_an_unknown_handle_returns_a_typed_error` naming the
  handle, so M4-008 can decide to drop and respawn.
- The delete path costs one poll per frame and no more: the in-game `sixm_client_tick_cost_us` p99
  stays ≤ 600 µs with a delete in flight.

## Notes / references

- The 60-frame confirmation window is *initial, tune in M2*
  ([game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines)); the tuned
  value is build data alongside `[spawn] timeout_frames`.
- "Never deleted twice" is the rule that keeps a stale handle from removing a recycled entity
  ([game-adapter.md OQ1](../game-adapter.md#open-questions)).
- Decision refs: [ADR-0020](../decisions/0020-fault-policy.md), [ADR-0021](../decisions/0021-tick-without-fibers.md),
  R2, D15.
