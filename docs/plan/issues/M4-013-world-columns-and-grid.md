# `sixm-world`: replicated columns, `apply` and the spatial grid

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/world, type/feature
- Size: M
- Depends on: M3-007
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

M3-007 built the structure-of-arrays store and the generational ids, sized for 2 048 entities. Sync needs
more than identity from it: the columns of [networking.md §3](../networking.md#3-data) that ownership,
validation, interest selection and snapshot building read, one write path for a validated update
(`World::apply`), and a spatial index that answers "the nearest N of this kind" inside the tick — the query
behind R4 ([§8](../networking.md#8-interest-management-r4)).

That is networking work-order row 13, which no milestone-list issue named: it is the server-side substrate
the other M4 issues stand on, and it is where the 88 B per entity figure of §3 is either true or not.

## Scope

- `crates/core/world/src/store.rs`: the columns of [§3](../networking.md#3-data) — `generation`, `kind`,
  `model`, `position`, `velocity`, `rotation`, `speed`, `movement`, `health`, `owner`, `ownership_state`,
  `player`, `attached_to`, `seat`, `bucket`, `last_update_tick`, `violations` — with `kind`, `model`,
  `position`, `grid`, `rebuild_grid`, `spawn`, `despawn` and `apply`. `model` is written only by the
  server-authoritative spawn path ([M4-016](M4-016-server-entity-creation-and-spawned-message.md));
  `apply` never writes it, so a client update cannot change what an entity is.
- `crates/core/world/src/entity.rs`: the parts of generation reuse and free-list handling that M3-007 left
  to the first consumer: a bump on reuse, a stale id resolving to `None`.
- `crates/core/world/src/grid.rs`: `SpatialGrid` with `insert`, `remove` and `nearest(center, kind, want)`
  over a 3x3 cell neighbourhood for `cell_size_m = 100`, a bounded candidate list, and deterministic
  tie-breaking by `EntityId`.
- `crates/core/world/src/player.rs`: `PlayerRecord` with the focus point (the player's ped, or the camera
  when detached), the routing bucket and the session binding, and the stored position the rejoin path
  reads.
- `crates/core/world/src/tick.rs`: the columns' hand-off to `WorldTick::advance` for this milestone's steps
  (drain, apply, advance), leaving the scripting and event steps to M6.

## Out of scope

- Identity and the base store as landed by M3-007; this issue extends it, it does not rewrite it.
- Interest selection itself: [M4-005](M4-005-interest-management-v1.md) consumes `nearest`.
- Ownership state transitions and the seat rules: [M4-003](M4-003-ownership-transfer-take-back.md); this
  issue stores `ownership_state`, it does not decide it.
- Validation policy: [M4-004](M4-004-server-validation.md).
- A spatial index better than a bucketed grid, and the M9 tick profiling: M9-001, M9-004.
- Routing buckets as separate worlds: M6. `bucket` is stored and always 0 in v1.

## Acceptance criteria

- `cargo test -p sixm-world column_sizes` asserts the per-column byte costs and the 88 B padded total of
  [§3](../networking.md#3-data), so 2 048 entities cost about 176 KB.
- `cargo test -p sixm-world generation_reuse` covers reuse bumping the generation, a stale id yielding
  `None` from `kind`/`position`/`apply`, and the free list never handing out a live index.
- `cargo test -p sixm-world grid_nearest_matches_bruteforce` compares `nearest` against a brute-force
  nearest-N on random distributions across cell boundaries, including ties broken by `EntityId`.
- `cargo test -p sixm-world grid_churn` inserts, removes and re-inserts entities over 10 000 operations and
  asserts the grid still matches brute force (a stale cell entry is the failure mode this catches).
- `cargo test -p sixm-world apply_is_total` shows `apply` either writes a validated update or returns an
  error, never a partial write, and that an update for an unknown or stale id is refused.
- `crates/core/world/benches/grid_nearest_64.rs::grid_nearest_64` <= 50 µs for 2 048 entities: B5's
  interest share.
- `cargo test -p sixm-world --release no_alloc` reports 0 allocations per tick for the drain/apply/advance
  path in steady state: B8.
- `cargo xtask layering` stays green, and `sixm-world` still depends only on `sixm-common`
  ([architecture.md](../architecture.md#dependency-graph)).

## Notes / references

- [ADR-0006](../decisions/0006-netcode-authority.md): data-oriented state is a requirement, not a style
  choice (D15); [ADR-0015](../decisions/0015-performance-budgets.md) owns B5 and B8.
- The store is the reason `sixm-sync` indexes arrays instead of iterating hash maps: deterministic order is
  what makes recorded replays reproduce ([observability.md §7.5](../observability.md#75-replay-and-determinism)).
  This issue must not introduce a map whose iteration order reaches a snapshot.
- M3-007's scope overlaps row 13 by design; if M3 lands the store without the columns, this issue adds them
  and nothing else. From M3-007: `generation`, `kind`, `model`, `position`,
  `velocity`, `movement`, `health`, `flags`, `owner`, `bucket`, and `heading`, which `rotation`
  replaces. From this issue: `rotation`, `speed`, `ownership_state`, `player`, `attached_to`, `seat`,
  `last_update_tick`, `violations`.
- Open question, recorded: with routing buckets in M6, is one flat grid per bucket, or one grid with a
  bucket filter? v1 has a single bucket, so this issue ships the flat grid and leaves the field for M6.
