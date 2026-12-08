# Read local player state: position, heading, velocity, movement, animation, vehicle, seat

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: S
- Depends on: M1-004, M2-007, M2-002
- Budget: B1 (≤ 1 ms per frame)

## Context

[game-adapter.md §12](../game-adapter.md#12-reading-player-state-for-sync) fixes the read: one call
per field, all inside the batch, none per present. Velocity is derived from `GET_ENTITY_SPEED` ×
`GET_ENTITY_FORWARD_VECTOR` because the reference table has no velocity getter for 1.0.2.1, which
costs one extra call and is exact only along the forward axis; M1-004 measured the real per-frame
cost. Reads are throttled to the snapshot rate, not the frame rate, so at 60 fps a 30 Hz read runs
every other frame.

This issue is what makes the M2 exit's "prints the local player state each frame" possible and it
produces the `PlayerState` (64 bytes) that `sixm-sync` sizes its snapshot from in M4.

## Scope

- `crates/adapters/gta6/src/player.rs`: `Player` over the local ped, `state()` building `PlayerState`
  from seven calls, `in_vehicle()` returning `(vehicle, seat)`.
- `crates/adapters/gta6/src/camera.rs`: `Camera::position`, `Camera::forward` over the game camera.
- `crates/adapters/gta6/src/world.rs`: the `Player` accessor on `Game`.

## Out of scope

- Sending the state anywhere: `sixm-net` and M4-011.
- Remote entity interpolation: M4-006.
- A velocity getter that does not exist: if M1-004 finds one, this issue drops a row and that is a
  one-line edit ([game-adapter.md §7 spike table](../game-adapter.md#7-spike-dependencies)).

## Acceptance criteria

- `cargo test -p sixm-gta6` includes `player_state_maps_seven_calls_to_64_bytes` over a fake invoker
  that returns fixed cells per native name, asserting the field offsets and the `PlayerState` size.
- `cargo test -p sixm-gta6` includes `velocity_is_speed_times_forward_vector` (including the
  lateral-motion loss documented in [§12](../game-adapter.md#12-reading-player-state-for-sync)) and
  `seat_is_absent_when_not_in_a_vehicle`.
- `cargo test -p sixm-gta6` includes `missing_field_native_returns_not_in_build_with_the_name`, so a
  build without `GET_ENTITY_SPEED` reports the native by name.
- In game, the local player state is printed each frame at the snapshot rate: the in-game entry in
  [game-adapter.md §6](../game-adapter.md#6-tests) shows one log line per read with position, heading,
  velocity, movement, animation, vehicle and seat while walking, sprinting, driving and sitting as a
  passenger.
- In game, the read adds no more than its share of B1: `sixm_client_tick_cost_us` p99 stays ≤ 600 µs
  with the read enabled and the delta between the two runs is recorded.
- The per-call cost of the read is `cargo bench -p sixm-gta6 --bench invoker_call`, criterion group
  `player_state_11_calls`, and the number is written into
  [game-adapter.md §12](../game-adapter.md#12-reading-player-state-for-sync).

## Notes / references

- Open question ([game-adapter.md OQ3](../game-adapter.md#open-questions)): a real velocity native on
  1.0.2.1. M1-004 answers; if one exists, velocity becomes one call and the drift in the derived value
  disappears.
- Open question ([game-adapter.md OQ4](../game-adapter.md#open-questions)): which animation dict and
  clip ids the game uses, and whether `IS_ENTITY_PLAYING_ANIM` can be asked without knowing them.
  M2 measurement, owned here: if the answer is "no usable anim native", the movement blend ships
  alone and remote animation becomes interpolation, which grows the snapshot in
  [networking.md](../networking.md).
- `Camera` is in the trait set and has no consumer until M4; the read is two calls and the same shape
  as an entity read, so it rides along rather than getting its own issue.
- Decision refs: D15, [ADR-0020](../decisions/0020-fault-policy.md).
