# Single-player state suppression: ambient world, wanted level, story, autosave

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-014, M2-002, M2-007, M2-009
- Budget: B1 (<= 1 ms CPU added to the game thread; per-call cost measured here)

## Context

A connected SixM client still runs the single-player world underneath: ambient peds and traffic
spawn, the wanted level reacts, story missions and phone triggers fire, and the game autosaves.
Each client would show its own single-player world around the shared server world. The requirement
and the build-data slots are stated in
[game-adapter.md §14.1](../game-adapter.md#141-single-player-state-suppression-and-environment-application);
every slot is `to measure` and no native name is asserted anywhere yet. This issue measures the five
`[suppression]` slots and implements `World::suppress_single_player_state`
([M2-001](M2-001-game-api-traits.md)).

The discovery half is [M1-014](M1-014-suppression-and-environment-natives-discovery.md) (spike 14:
the five slots' natives, call frequencies and persistence); this M2 issue owns implementing the
findings whichever milestone measures them first.

## Scope

- `crates/adapters/gta6/src/build_data.rs`: `[suppression]` slots (`ambient_peds`,
  `ambient_traffic`, `wanted_level`, `story_triggers`, `autosave`) resolve to `[natives]` entries
  with measured ids, `args_cells`/`returns_cells` and a cited source, per
  [§7.3](../game-adapter.md#73-filled-example-for-1021)'s rules. Unmeasured slots stay `to measure`
  and the trait method returns `Error::NotInBuild` for them.
- `crates/adapters/gta6/src/world.rs`: `suppress_single_player_state` applying the measured slots on
  the elected tick (re-applied after loading transitions if the spike shows they reset), plus the
  `TickStats` suppression-unavailable flag §14.1 requires while any slot is unmeasured.
- `crates/core/game-api`: no change (the method is M2-001's).

## Out of scope

- Environment natives (time/weather): [M2-023](M2-023-environment-natives-time-and-weather.md).
- The `Environment` wire message and server clock: [M4-017](M4-017-environment-clock-and-weather-replication.md).
- Interest management and remote-entity spawning order: M4-005/M4-007 consume the applied-before-
  first-spawn ordering of §14.1.

## Acceptance criteria

- In game, per slot, recorded against §14.1's table: with suppression applied, no ambient ped or
  traffic spawns in a 2-minute observation around the local player; wanted level stays 0 after a
  simulated crime; no story/phone mission starts; no save is written while connected. A slot that
  cannot be held is recorded as unmeasured/failed with the attempt, not silently dropped.
- For each measured slot the PR records native name, id, cell counts, source citation, required call
  frequency, and whether the effect survives a loading screen; `data/builds/<id>.toml` carries
  exactly those values and no invented ones.
- `cargo test -p sixm-gta6 suppression_slots` covers: `to measure` slot -> `NotInBuild` naming the
  slot and the unavailable flag set; measured slot -> cells staged match `args_cells`.
- Cost: measured calls per tick and per-call µs are recorded in the PR against `call_budget_us`
  (§10); if holding a slot needs calls every tick beyond the batch budget, that number is the
  finding and the flag behaviour of §14.1 applies to that slot.

## Notes / references

- Open question 14 of [game-adapter.md](../game-adapter.md#open-questions). The discovery half is
  [M1-014](M1-014-suppression-and-environment-natives-discovery.md); if the spike lands first, this
  issue consumes its numbers and only implements.
- The loader's `to measure` rule ([§7.1](../game-adapter.md#71-confidence), M2-002) is what keeps an
  unmeasured slot out of a native call; this issue must not weaken it for these slots.
