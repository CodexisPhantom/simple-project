# Environment natives: set time of day and weather from the server

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-014, M2-002, M2-007, M2-009
- Budget: B1 (<= 1 ms CPU added to the game thread; application is rare, not per-tick)

## Context

Time of day and weather are server state ([networking.md §4.1](../networking.md#41-environment-clock-and-weather)):
the server sends `Environment { version, minute_of_day, weather }` and every client must show the
same sky. Applying it needs two natives that are currently build-data slots (`[environment]`,
confidence `to measure`, [game-adapter.md §14.1](../game-adapter.md#141-single-player-state-suppression-and-environment-application)).
This issue measures them and implements `World::set_time_of_day` / `set_weather`
([M2-001](M2-001-game-api-traits.md)).

## Scope

- Measurement: candidate natives for clock set and weather set in the reference table, called in
  game; record name, id, `args_cells`/`returns_cells`, source, and — for weather — whether it is
  settable by a small integer index (the `weather: u16` wire field) or only by name/hash. The
  `[weather]` table in build data maps wire index -> native argument either way.
- `crates/adapters/gta6/src/world.rs`: `set_time_of_day(minute_of_day)`, `set_weather(index)`;
  argument validation (minute < 1440, index inside `[weather]`) before any call, `NotInBuild` while
  a slot is `to measure`.
- `data/builds/<id>.toml`: measured `[environment]` natives and `[weather]` entries with sources.

## Out of scope

- The `Environment` message, server clock and heartbeat: [M4-017](M4-017-environment-clock-and-weather-replication.md).
- Ambient suppression: [M2-022](M2-022-single-player-state-suppression.md).
- Weather transitions/blending niceties beyond what the measured native does natively.

## Acceptance criteria

- In game: set minute of day and each `[weather]` index in turn; the visible clock and weather
  match, recorded with the native values used. If weather is not index-settable, the recorded
  name/hash mapping is committed instead and the PR states it.
- `cargo test -p sixm-gta6 environment_apply` covers: out-of-range minute/index refused before any
  native call; `to measure` slot -> `NotInBuild`; staged cells match `args_cells` for a measured slot.
- The build file still parses under M2-002's loader (`parses_1021_file`), with the new entries at
  `reference` confidence until run in the M2 exit test.

## Notes / references

- Open questions 15 and 17 cross-reference this measurement ([game-adapter.md](../game-adapter.md#open-questions),
  [networking.md](../networking.md#open-questions)).
- The discovery half is [M1-014](M1-014-suppression-and-environment-natives-discovery.md); this
  issue owns implementing whatever the spike finds.
