# Interest management v1 (nearest N per build)

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/world, type/feature
- Size: M
- Depends on: M1-005, M3-001, M3-007, M4-013
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (938 B per saturated snapshot, 20 070 B/s per client)

## Context

R4 is a hard limit: the client can render only a bounded number of peds and vehicles, so each client
receives only the nearest N of each kind ([§8](../networking.md#8-interest-management-r4)). Selection
therefore *is* the bandwidth model — once the world holds more players than N, per-client cost stops
growing, which is the O(N) claim of [§10.3](../networking.md#103-64-and-128-players).

N is a game fact, not a SixM fact: spike 5 (M1-005) measured entity limits and M2 measures what the
client actually renders, so the values ship in build data and `Welcome` states them to the client,
making a retune a data change and not a client release.

Work-order coverage: [networking.md](../networking.md#5-work-order) row 15.

## Scope

- `crates/core/sync/src/interest.rs`: `InterestSet`, `select`, `InterestDiff`, `InterestConfig`
  (`n_ped` 64, `n_vehicle` 16, `cell_size_m` 100, `hysteresis` 1.2).
- The five selection rules in order ([§8](../networking.md#8-interest-management-r4)): always include the
  client's own and owned entities; always include the vehicle its ped is in and all occupants; filter by
  routing bucket; fill by distance from the focus point, ties broken by `EntityId`; apply hysteresis
  against the previous set.
- Removal: an entity leaving the set gets a reliable `EntityExit`
  ([§8](../networking.md#8-interest-management-r4)), through the control message of M3-001.
- Entry is this issue's other half of the diff: an entity entering the set gets a reliable
  `EntitySpawned { entity, kind, model }` before its first snapshot record (§7.6,
  [M4-016](M4-016-server-entity-creation-and-spawned-message.md)), driven by the same `InterestDiff`
  so spawn and exit stay paired by construction.
- Cadence: recomputed at 5 Hz, not per snapshot, with the pass spread across ticks.
- N and the cell size read from build data through `SyncConfig`, and stated in `Welcome`.
- A selection counter (entities in, entities out, selection duration) that
  [M4-011](M4-011-client-counters.md) surfaces in `sixm_client_entities_remote`.

## Out of scope

- The spatial index itself: [M4-013](M4-013-world-columns-and-grid.md) provides `SpatialGrid::nearest`
  and the bucket field.
- The client's reaction to `EntityExit`, the 60-unseen-snapshot safety net and the spawn side:
  [M4-007](M4-007-join-leave-spawn-despawn.md).
- A better-than-bucketed index and the per-client bandwidth ceiling: M9-001 and M9-002.
- Routing buckets as separate worlds: M6. v1 selects inside bucket 0 only.

## Acceptance criteria

- `cargo test -p sixm-sync always_include` covers rules 1 and 2: a client's own ped, the entities it
  owns, the vehicle its ped is in and that vehicle's occupants are in its set regardless of distance.
- `cargo test -p sixm-sync bucket_filter` shows entities in another bucket are never selected, and the
  test states that v1 has one bucket (the case becomes live in M6).
- `cargo test -p sixm-sync nearest_deterministic` fills the rest by distance with `EntityId` as the tie
  break, and produces the identical set across 20 repeated calls on the same world (stability).
- `cargo test -p sixm-sync hysteresis` shows a member staying while inside 1.2 r and a newcomer entering
  only inside r, so an entity at the boundary cannot flap.
- `cargo test -p sixm-sync set_recomputed_at_5hz` asserts the pass runs on 1 tick in 6 and not per
  snapshot, and that a diff is empty for an unchanged world (no `EntityExit` churn).
- `cargo test -p sixm-sync saturated_bandwidth` places 300 peds and 60 vehicles around one client and
  asserts the set stops at 64 and 16, so the snapshot stays at 938 B (with
  [M4-002](M4-002-delta-compression-acked-baselines.md)): B6.
- `crates/core/sync/benches/interest_select_2048.rs::interest_select_2048` <= 50 µs for 2 048 entities, touching at
  most 3x3 cells: B5.
- `crates/core/world/benches/grid_nearest_64.rs::grid_nearest_64` (owned by
  [M4-013](M4-013-world-columns-and-grid.md)) is the number this pass depends on; both run in CI.
- `sixm-bot` check: two bots crossing paths at 1 m apart for 200 ticks produce a set that changes
  monotonically, with no entity entering and leaving more than once
  ([§6 tests row 15](../networking.md#6-tests)).
- N changes without code: setting `n_ped = 32` in the source of N (build data) changes the saturated
  snapshot size linearly and passes the same tests.

## Notes / references

- R4 and spike 5 in [risks.md](../risks.md); the spike's limit is consumed here and re-measured in M2 as
  open question 2 of [networking.md](../networking.md#open-questions).
- Resolved: build data `[limits]` (`max_remote_peds`/`max_remote_vehicles`) is the ceiling and the
  game fact; `SyncConfig.n_ped`/`n_vehicle` is the server operator's choice at or below that ceiling;
  `Welcome` states the effective values ([§8](../networking.md#8-interest-management-r4),
  [game-adapter.md §7.2](../game-adapter.md#72-schema)). No `[interest]` block is added. This issue
  asserts the config value never exceeds the build-data ceiling when both are present, and fails
  closed at server start if it does.
- Selection cost is 3 ms/s per client at 5 Hz ([§8](../networking.md#8-interest-management-r4)), well
  inside the tick; the 50 µs bench is the guard against a regression, not the measured expectation.
- Hysteresis and the 100 m cell size are "initial, tune in M9" and live in config.
