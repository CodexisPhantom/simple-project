# Spatial index for interest management

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/world, area/sync, type/feature, status/provisional
- Size: M
- Depends on: M4-005, M0-004
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick)

## Context

Interest management chooses which entities each client receives
([../networking.md#8-interest-management-r4](../networking.md#8-interest-management-r4)). The query runs
through `SpatialGrid::nearest` with `cell_size_m = 100`, so a nearest-N query touches at most 3×3 cells,
and the set is recomputed at 5 Hz. Both numbers, and `n_ped = 64` / `n_vehicle = 16`, are marked
"initial, tune in M9" in that section.

M4-005 built the first version against the D1 scenario, where the world holds a handful of entities and
one recording's worth of vehicles. M9 is the first milestone where the world holds thousands of entities
and 128 sessions query the same grid: 128 clients × 5 Hz = 640 selections per second, and the tick sees
those spread over 30 Hz, i.e. about 22 selections per tick. At the 50 µs budget of
[../networking.md#6-tests](../networking.md#6-tests) that is 1.1 ms per tick, 6.6% of B5, with no room
left for the grid to degrade as the entity count grows.

The danger is not the algorithm (a bucketed grid is O(cells + candidates)); it is the per-query
allocation. A candidate `Vec` and a sort scratch buffer allocated per client per query is exactly the
steady-state allocation B8 forbids, and a growing candidate list turns the sort into the dominant cost
at 4 096 entities ([../performance.md#budgets](../performance.md#budgets), ADR-0015).

## Scope

- `crates/core/world/src/grid.rs`: the query owns a bounded candidate buffer reused across calls (no
  `Vec` growth in steady state, B8); insert and remove stay O(1) on spawn and despawn; nearest-N returns
  a slice, not an owned collection.
- `crates/core/sync/src/interest.rs`: selection over that candidate slice with the always-include rules,
  the bucket filter and hysteresis of §8 unchanged in behaviour; the previous set is kept per client and
  reused, not rebuilt.
- Re-derive the §8 constants from the measurements of this issue: `n_ped`, `n_vehicle`, `cell_size_m`,
  `hysteresis` and the 5 Hz recompute rate. Any value that changes goes into build data or `SyncConfig`,
  never into code ([../networking.md#1-crates-and-modules](../networking.md#1-crates-and-modules)).
- Re-run the two benches at larger worlds: `grid_nearest_64` and `interest_select_2048` in
  `crates/core/world/benches/` and `crates/core/sync/benches/`, adding a 4 096-entity case that the plan
  does not currently budget (see Notes).
- Update §6 rows 13 and 15 and §8 of [../networking.md](../networking.md) with the measured values and
  drop the "initial, tune in M9" markers this issue settles.

## Out of scope

- Interest set striping into datagrams and the bandwidth ceiling: M9-002.
- Changing `n_ped` from the game's real render limit: that number comes from M2 and M1-005, this issue
  only tunes the server-side choice inside it (R4, [../risks.md](../risks.md)).
- A second selection algorithm (BVH, k-d tree, hashed grid variants): only if the 4 096 case misses its
  budget, and then as an explicit note in the pull request, not as an unplanned rewrite.
- Any client-side change: the client receives a set, it does not compute one.

## Acceptance criteria

- `cargo bench -p sixm-world -- grid_nearest_64` stays <= 50 µs at 2 048 entities, and the new
  4 096-entity case is within the budget written into that bench's own comment in the pull request.
- `cargo bench -p sixm-sync -- interest_select_2048` stays <= 50 µs, measured with the hysteresis pass
  included.
- Behaviour is unchanged where it must be: a new test `interest_set_golden` in
  `crates/core/sync/tests/interest.rs` replays 200 ticks of a recorded M4 session and asserts the same
  entity sets as the M4 implementation, with the same `EntityId` tie-break.
- No allocation in the query: the counting-allocator run of M9-011 reports 0 allocations for the interest
  and grid loops; until that harness exists, a `Vec::capacity` assertion in the grid test proves the
  buffer is not regrown.
- The server keeps B5 with 128 sessions: `sixm_server_tick_us` p99 from a M9-003 step-up run stays under
  16.6 ms, and its per-span interest share is reported by M9-004's report.
- At 128 sessions, selection costs at most 1.1 ms per tick (22 selections × 50 µs), which the report
  confirms as measurement, not arithmetic.
- §8 of [../networking.md](../networking.md) carries the measured numbers with no "tune in M9" left in
  the rows this issue owns.

## Notes / references

- Spikes that can change this issue: M1-005 (client entity limits and N per build). A smaller N shrinks
  the candidate list the sort must handle and can make the 4 096 case trivial; a larger N does the
  opposite. M1-006 cannot: the grid runs on the server, which no transport choice reaches.
- Budget arithmetic: 128 clients × 5 Hz = 640 selections/s; at 30 Hz that is 22 per tick; at 50 µs each,
  1.1 ms of the 16.6 ms B5, leaving the other 93% for validation, delta encoding and scripts.
- Open question, for the owner before the 4 096 case is written: [../networking.md#6-tests](../networking.md#6-tests)
  budgets `grid_nearest_64` only at 2 048. Whether the M9 world reaches 4 096 entities depends on the
  step-up scenario (bots on foot plus vehicles), so the new budget is set from the M9-003 run rather than
  guessed here.
- Open question: [../networking.md#8-interest-management-r4](../networking.md#8-interest-management-r4)
  recommends 100 m cells "a tenth of a typical 500 m view distance". If the M9 scenario spreads players
  over a whole map, most cells are empty and the fixed 3×3 walk wastes four lookups; a ring search over
  occupied cells only is the fallback, measured before it is adopted.
- The grid itself is not a frozen issue: it was built by work-order row 13 of
  [../networking.md#5-work-order](../networking.md#5-work-order) inside M4. This issue owns the M9 half of
  it, which is why it depends on M4-005 and not on a separate world-side id.
- Related: [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
  steps 5 and 6, ADR-0015.
