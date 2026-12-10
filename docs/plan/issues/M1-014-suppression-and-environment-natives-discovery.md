# Spike 14: single-player suppression and environment natives (discovery)

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-gta6, type/spike, platform/windows
- Size: M
- Depends on: M1-004
- Budget: B1 (≤ 1 ms per frame; the calls measured here must fit inside it)

## Context

A connected SixM client still runs the single-player world underneath: ambient peds and traffic
spawn, the wanted level reacts, story missions and phone triggers fire, and the game autosaves.
Each client would show its own single-player world around the shared server world, and its own
clock and weather instead of the server's ([networking.md §4.1](../networking.md#41-environment-clock-and-weather)).
The build-data slots for both halves exist and are all `to measure` — no native name is asserted
anywhere yet: `[suppression]` (ambient peds, ambient traffic, wanted level, story triggers,
autosave), `[environment]` (set time of day, set weather) and `[weather]` (index table), stated in
[game-adapter.md §14.1](../game-adapter.md#141-single-player-state-suppression-and-environment-application).

This spike is the discovery half only: find the natives, call them in game behind the `spike`
feature, and record what holds. Implementing the measured slots in the adapter is
[M2-022](M2-022-single-player-state-suppression.md) (suppression) and
[M2-023](M2-023-environment-natives-time-and-weather.md) (environment), which consume this spike's
numbers and own whatever the spike cannot settle.

## Scope

- Candidate natives for the five `[suppression]` slots and the two `[environment]` slots, from the
  reference table, called in game through the invoker (M1-004) on the carrier thread.
- Per suppression slot: native name, id, `args_cells`/`returns_cells`, required call frequency to
  hold the effect, whether the effect survives a loading screen, and per-call cost.
- For weather: whether it is settable by a small integer index (the `Environment.weather: u16`
  wire field) or only by name/hash, and the `[weather]` index → native argument mapping either way.
- A 2-minute in-game observation per suppression slot with the effect applied: ambient spawns,
  wanted level after a simulated crime, story/phone triggers, save writes.

## Out of scope

- Implementing `suppress_single_player_state`, `set_time_of_day` or `set_weather` in the adapter:
  [M2-022](M2-022-single-player-state-suppression.md) and
  [M2-023](M2-023-environment-natives-time-and-weather.md).
- The `Environment` wire message, server clock and heartbeat:
  [M4-017](M4-017-environment-clock-and-weather-replication.md).

## Acceptance criteria

- Written result: a "Spike 14 result" subsection in game-adapter.md §14.1 recording, per slot, the
  native name/id/cells/source (or "no usable native found", with the candidates tried), the call
  frequency that holds the effect, loading-screen persistence, and measured per-call cost.
- The `[suppression]`, `[environment]` and `[weather]` blocks of the build file carry the measured
  values; a slot with no measurement stays `to measure` with the reason recorded there, never a
  guessed name or id.
- In game: with suppression applied, the 2-minute observation shows no ambient ped or traffic spawn
  around the local player, wanted level stays 0 after a simulated crime, no story/phone mission
  starts, and no save is written while connected — or the specific slot that failed is recorded as
  failed with the attempt, so §14.1's visible-degraded flag is the v1 behaviour for that row.
- Weather is answered one way or the other: index-settable (with the index list), or name/hash only
  (with the mapping committed in `[weather]`).
- Answers open questions 14 and 15 of [game-adapter.md](../game-adapter.md#open-questions).

## Notes / references

- Sizing: M, because there are seven slots to probe in game, not seven to look up. If the machine
  runs short, drop the loading-screen persistence probe, record it as unmeasured, and say so in
  the result; do not drop a slot silently.
- The loader's `to measure` rule ([game-adapter.md §7.1](../game-adapter.md#71-confidence),
  M2-002) is what keeps an unmeasured slot out of a native call; this spike must not weaken it.
- Owner label: dev-a, per [risks.md](../risks.md).
