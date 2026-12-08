# Interpolation buffer and remote entity driver

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, area/sync, area/client, type/feature
- Size: M
- Depends on: M3-002, M4-001, M2-013
- Budget: B1 (<= 1 ms CPU added to the game thread; `interp_sample` <= 100 ns)

## Context

An observer never sees an owner's entity at the owner's time: it renders it one interpolation delay in
the past, sampled between the last snapshot states ([§9](../networking.md#9-interpolation-on-the-observer)).
That is what makes D1's 20 Hz snapshot rate enough — the position error is the interpolation chord
(2 cm for a sprinting ped, 6 cm for a vehicle) instead of the staleness error, which at 8 m/s would
already be 0.8 m ([§5.5](../networking.md#55-quantization-against-the-d1-thresholds)).

The delay is not error: the D1 comparison pairs samples on the server tick each one represents, so this
issue's job is to be honest about which tick is being displayed ([observability.md §6.1](../observability.md#61-timeline)).

This is the remote entity driver of the client frame: the part of
[architecture.md's frame](../architecture.md#one-client-frame) step 4 that moves an entity, without the
frame plumbing ([M4-015](M4-015-client-frame-and-queues.md)).

Work-order coverage: [networking.md](../networking.md#5-work-order) row 17.

## Scope

- `crates/core/sync/src/interpolation.rs`: `InterpolationBuffer` (at most 8 samples per entity, a ring),
  `InterpolationClock`, `push`, `sample`, `observe_arrival`, `delay_ms`.
- Sampling: linear interpolation of position and velocity, shortest-arc interpolation of yaw, pitch and
  roll; beyond the newest sample, hold for peds then a 100 ms blend when a sample arrives, and linear
  velocity extrapolation for at most 100 ms for vehicles
  ([§9](../networking.md#9-interpolation-on-the-observer)).
- Delay: `interp_delay = clamp(2 x snapshot_interval + jitter_p95, 2 x interval, 5 x interval)`, never
  below the `interp_delay_ms` the server sent in `Welcome`, so both ends agree on "inside the budget".
- `crates/core/client/src/session.rs`: the client's server-tick clock, anchored on `Welcome.server_tick`
  and corrected by `TimeSync` at 1 Hz ([§4](../networking.md#4-tick-and-snapshot-rates)).
- `crates/core/client/src/entity.rs`: the driver itself — per frame, sample each remote entity and call
  the game-api transform setters of M2-013 (`SET_ENTITY_COORDS_NO_OFFSET`, `SET_ENTITY_HEADING`), with a
  ped inside a vehicle not moved at all ([game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines)).
- The estimate of `sample_tick` that [M4-009](M4-009-position-log-wiring.md) writes to the position log.

## Out of scope

- Decoding datagrams and the handle table: [M4-001](M4-001-ped-vehicle-snapshot-encoding.md),
  [M4-002](M4-002-delta-compression-acked-baselines.md).
- The frame order, the SPSC queues and echo reconciliation: [M4-015](M4-015-client-frame-and-queues.md).
- Spawning and despawning remote entities: [M4-007](M4-007-join-leave-spawn-despawn.md).
- Native-side smoothing: only if open question 5 says the game jitters (see Notes).
- Scripted extrapolation rules: M6.

## Acceptance criteria

- `cargo test -p sixm-sync interp_between_samples` reproduces a two-sample bracket exactly (position on
  the segment, rotation on the shortest arc) and a three-sample bracket across one lost snapshot.
- `cargo test -p sixm-sync interp_extrapolation_cap` shows a ped holding then blending over 100 ms and a
  vehicle extrapolating linearly for at most 100 ms, never past it.
- `cargo test -p sixm-sync interp_delay_adaptation` asserts the clamp `[2 x interval, 5 x interval]`
  widens with `jitter_p95` and that the client never goes below the server's `interp_delay_ms`.
- `crates/core/sync/benches/interp_sample.rs::interp_sample` <= 100 ns per remote entity: B1 share.
- `cargo test -p sixm-sync clock_from_timesync` shows the tick clock converging inside +/-5 ms from a
  `TimeSync` round trip at 100 ms RTT.
- `sixm-bot` check: a 100 ms RTT `walk` run records no stall in the bot log and the 8-sample buffer never
  empties below three samples while the link delivers 20 Hz
  ([§6 tests row 17](../networking.md#6-tests)).
- Trace replay: replaying a recorded client capture through `ReplayTransport` produces the same sample
  sequence twice (with [M4-010](M4-010-bot-recording-and-replay.md)'s digest).
- In-game check (2 real clients, described in the pull request): one walks past the other in a straight
  line and the observer sees no stepping or teleporting; the recorded samples show the expected chord
  error, not a jump.

## Notes / references

- [ADR-0006](../decisions/0006-netcode-authority.md), [ADR-0021](../decisions/0021-tick-without-fibers.md)
  (no fibers anywhere in the tick path).
- [game-adapter.md §12](../game-adapter.md#12-reading-player-state-for-sync) fixes what the owner reads;
  this issue consumes only what arrives on the wire, so the two halves of the state path stay separate.
- Open question 5 of [networking.md](../networking.md#open-questions): does the game move a remote entity
  cleanly when its transform is written every tick, or does it need native smoothing? If it jitters or
  ragdolls, §9 gains a decaying-offset smoothing layer, the buffer contract does not change, and part of
  the D1 error budget moves into the game-side share. The in-game check above is the evidence.
- Open question 6: real jitter and loss on consumer links; the 100 ms buffer must hold at p99. Measured
  here on the simulated link (M3-009), then on the internet in M9.
- Added display latency to a remote entity is 150 ms at 100 ms RTT (one-way plus the buffer); it is
  latency, not error, and it must not be logged as error — the `sample_tick` field is what prevents it.
