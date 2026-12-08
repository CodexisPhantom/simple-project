# `sixm-world`: structure-of-arrays entity store with generational ids

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-world, type/feature
- Size: M
- Depends on: M3-015, M0-004
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

D15 fixes the shape: data-oriented state, structure of arrays plus generational ids, no ECS framework
in v1. `sixm-world` holds server-side world state so a server client cannot be trusted with it
([ADR-0006](../decisions/0006-netcode-authority.md)) and so the world can later be partitioned across
processes without changing anything above it (ADR-0006, consequences).

The generational id is the safety property that makes stale references detectable: a 20-bit index plus
a 12-bit generation in `sixm-common::id` (M3-015), a free list that bumps the generation on reuse, and
a lookup that returns nothing for a stale handle. Without it, an entity id that arrives twice in one
snapshot could address a different ped.

This issue is [networking.md](../networking.md) work order row 13's storage half. Its spatial half —
`grid.rs` and bucketed nearest-N — belongs to interest management, which
[milestones.md](../milestones.md) places in M9-001; building it here would be the wrong milestone and
would have no caller before M4.

## Scope

- `crates/core/world/src/lib.rs`: crate doc, mod lines, re-exports.
- `crates/core/world/src/error.rs`: `Error`, `Result<T>`.
- `crates/core/world/src/entity.rs`: `EntityKind`, generation bumping, the free list, handle
  allocation and release, stale-handle detection.
- `crates/core/world/src/store.rs`: `World` — one column array per field per entity kind (position,
  heading, velocity, movement state, health, flags, owner, routing bucket), index-stable across a
  tick, with a spare-capacity policy so a spawn mid-tick does not reallocate.
- `crates/core/world/benches/apply.rs`: the per-update criterion benchmark.
- `crates/core/world/tests/store.rs`: spawn/despawn churn through the public API.

## Out of scope

- `grid.rs`, nearest-N queries and hysteresis (M9-001, interest management).
- `player.rs`, routing buckets and session binding, and `tick.rs` (M3-006 owns the tick loop; the
  player record lands with ownership in M4-003).
- Owned-entity validation and take-back (M4-004, M4-003).
- Any client-side mirror table: `sixm-client-core` arrives in M4.

## Acceptance criteria

- Unit tests: a released index reused for a new entity bumps its generation; a handle with the old
  generation resolves to nothing; generation wrap after 4 096 reuses of one index is detected and the
  index is retired rather than reused (assert the retirement count).
- Integration `crates/core/world/tests/store.rs`: 10 000 spawn/despawn cycles leave the free list and
  the column lengths consistent, no growth after warm-up, and every live handle resolves.
- The store's columns are contiguous arrays, asserted by a test that takes the byte length of each
  column and shows it is `count x size_of::<T>()` with no per-entity allocation.
- `cargo bench -p sixm-world --bench apply` reports one applied update at or below 200 ns. Derivation:
  the tick budget is 16.6 ms and the theoretical ceiling at 128 clients is 10 240 records per tick, so
  apply may spend 1.6 µs per record if it were the only work; 200 ns leaves 8x headroom for
  validation, interest and encode. The M0-004 gate fails CI on a regression over 10 percent.
- A counting-allocator test over 1 000 applied updates reports zero allocations (B8).
- `cargo xtask layering` passes; `sixm-world` depends on `sixm-common` only.

## Notes / references

- Bit split: 20-bit index and 12-bit generation as in
  [networking.md §5.1](../networking.md#51-primitives) and `crates/core/common/src/id.rs` (M3-015).
  Open question 9 of [networking.md](../networking.md#open-questions) asks how fast a 4-bit *client
  handle* generation wraps; the server-side 12 bits are not the same number and are not in question.
- Insertion and removal order must not reach any state a snapshot depends on
  ([observability.md §7.5](../observability.md#75-replay-and-determinism)): iteration is by index, in
  index order, never over a hash map.
- The plan lists `crates/core/world/benches/` as "tick, grid, apply" without naming the benchmark
  functions. `world_tick_empty` is M3-006's; this issue names its own `apply_update`. If the reviewer
  prefers one file for both, keep the two criterion names and merge the files.
