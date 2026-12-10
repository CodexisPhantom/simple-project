# Environment replication: server clock and weather to every client

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/client, type/feature
- Size: S
- Depends on: M3-001, M2-023, M4-007
- Budget: B6 (inside the 200 B/s control allowance, networking §10), B1 (apply is event-driven, not per-tick)

## Context

Only tick `TimeSync` existed, which synchronizes interpolation, not the in-game sky: without a
server clock and weather, every client shows its own single-player time and weather. The design is
[networking.md §4.1](../networking.md#41-environment-clock-and-weather): a small reliable
`Environment { version, minute_of_day, weather }` control message at join, on change, and on a 30 s
heartbeat, applied through `sixm-game-api` once M2-023 measures the natives.

## Scope

- `crates/core/sync/src/` (or world tick): server environment state (`minute_of_day`, `weather`,
  monotonic `version`), `[environment]` server config (initial values, `clock_rate`), broadcast to
  the bucket at join (right after `Welcome`), on change, and every 30 s (*initial, tune in M4*).
- `crates/core/client/src/`: store the latest `Environment`, ignore any version not strictly newer
  (replay/reorder is a no-op), advance the clock locally at the stated rate between messages, and
  apply changes via `World::set_time_of_day` / `World::set_weather`; while those return
  `NotInBuild`, log once per change and keep the values (the §4.1 dead-end rule).
- Tests for version monotonicity and heartbeat convergence.

## Out of scope

- Measuring the clock/weather natives: [M2-023](M2-023-environment-natives-time-and-weather.md).
- Script/operator commands to change weather: config change and server restart are enough for v1;
  the M6 server-script path can reuse the same broadcast.
- Weather transitions and blending beyond the measured native's own behaviour.

## Acceptance criteria

- `cargo test -p sixm-sync environment_broadcast`: a joining client receives `Environment` after
  `Welcome` before its first snapshot; a server-side change bumps `version` and reaches every client
  in the bucket and no client in another bucket.
- `cargo test -p sixm-client environment_apply`: a stale or replayed `Environment` (version <= last
  applied) changes nothing; a newer one is stored and applied through the game-api trait (fake game
  asserts the calls); `NotInBuild` from the adapter logs once per change and does not disconnect.
- `sixm-bot` check: after a config change and restart (or two bots straddling a heartbeat), both
  bots report the same `minute_of_day` (±1 for local advancement) and `weather` in their logs.
- Control-stream cost stays inside the §10 allowance: the heartbeat is one small frame per 30 s per
  client (asserted by frame-size test, ~12 B class).

## Notes / references

- [networking.md §4.1](../networking.md#41-environment-clock-and-weather) owns rates and fields;
  `TimeSync` is a different clock (interpolation) and is untouched.
- Weather index space is M2-023's measurement (networking open question 17); until it lands the
  server config indexes build-data `[weather]` entries that may all be `to measure`, and apply is
  the logged no-op above. That is the intended v1 behaviour, not a stub to hide.
