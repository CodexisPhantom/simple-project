# `sixm-game-api` traits: Game, World, Entity, Ped, Vehicle, Player, Camera, Input, Tick, Frame

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-game-api, type/feature
- Size: S
- Depends on: M0-003
- Budget: none

## Context

The traits are the only contract between game-agnostic client logic (`sixm-client-core`, M3/M4) and
the game. [game-adapter.md §11](../game-adapter.md#11-sixm-game-api-in-game-terms) gives the method
list and the reason every method is fallible; [architecture.md](../architecture.md#crates) makes
`sixm-game-api` a core crate with `#![forbid(unsafe_code)]` and a dependency on `sixm-common` only.
Layering rule 2 means no id, address, offset or third-party type may appear on a public item, so this
crate is what makes the M2 exit ("print local player state") possible without the caller knowing a
native exists.

Shapes come from the two spikes that called natives by hand: M1-004 fixed the cell counts and the
`retc` variants, M1-005 fixed the shape of a spawn request and its status. `PlayerState` is fixed at
64 bytes ([game-adapter.md §3](../game-adapter.md#3-data)), which the crate asserts rather than
documents, because `sixm-sync` sizes its snapshot from it.

## Scope

- `crates/core/game-api/src/lib.rs`: crate doc (Owns / Must not / Depends on / Entry points), mod
  lines, re-exports.
- `crates/core/game-api/src/error.rs`: one `Error` enum and `Result<T>`, following the M0-003
  template.
- `crates/core/game-api/src/game.rs`, `world.rs`, `entity.rs`, `ped.rs`, `vehicle.rs`, `player.rs`,
  `camera.rs`, `input.rs`, `tick.rs`, `frame.rs`, `geometry.rs`: the traits of
  [game-adapter.md §2](../game-adapter.md#2-public-interfaces) plus `ModelKey`, `SpawnId`,
  `SpawnStatus`, `PedRequest`, `VehicleRequest`, `EntityHandle`, `EntityKind`, `MovementState`,
  `AnimationState`, `Seat`, `PlayerState`, `Key`, `MouseButton`, `InputEvent`, `FrameId`, `Vec3`,
  `Heading`. Also `World::suppress_single_player_state`, `set_time_of_day(minute_of_day: u16)` and
  `set_weather(weather_index: u16)`
  ([game-adapter.md §11, §14.1](../game-adapter.md#141-single-player-state-suppression-and-environment-application));
  implementations return `NotInBuild` until M2-022/M2-023 measure the slots.
- `crates/core/game-api/Cargo.toml`: depends on `sixm-common` only.

## Out of scope

- Any implementation: `sixm-gta6` (M2-007 onward) implements these; `sixm-bot`'s fake game is M3-008.
- Netcode-facing accessors (owner id, snapshot encoding): `sixm-sync` owns those (M4).
- A stable ABI or serialization of these types.

## Acceptance criteria

- `cargo test -p sixm-game-api` passes and includes `player_state_is_64_bytes` (size and the four
  field offsets of [game-adapter.md §3](../game-adapter.md#3-data)) and `entity_handle_is_16_bytes`.
- `cargo test -p sixm-game-api` includes `every_trait_is_object_safe`, coercing each trait to
  `&dyn Trait`, because `Game::world` and friends return trait objects.
- `grep -n '0x' crates/core/game-api/src -r` finds no native id, RVA or offset, and
  `cargo xtask layering` passes with `sixm-game-api` classified as core.
- `cargo clippy -p sixm-game-api --all-targets -- -D warnings` is clean.
- A review pass confirms no public item names a game concept not in
  [game-adapter.md §11](../game-adapter.md#11-sixm-game-api-in-game-terms): a diff against that table
  has no extra row.

## Notes / references

- Deliberately not blocked on spikes (session C): this is the trait skeleton with no adapter
  (game-adapter.md work order row 10), and `sixm-bot`'s fake game (M3-008) needs it, so blocking it
  on M1-004/M1-005 would put the whole network chain behind the game spikes. The shapes that M1-004
  (cells, `retc`) and M1-005 (spawn request and status) confirm are amended by M1-013 if they
  disagree; the issues that consume them (M2-007, M2-012) do depend on those spikes.

- Open question (M1-005, [game-adapter.md OQ1](../game-adapter.md#open-questions)): if an
  `EntityHandle` is not stable for the life of an entity, `handle()` keeps its signature but every
  accessor gains a re-resolve, and this issue's `Entity` trait stays unchanged. Nothing to redesign.
- `Tick` and `Frame` are separate on purpose: with frame generation on, `Present` runs 2-4 times per
  tick ([ADR-0019](../decisions/0019-present-hook.md)), so UI and profiler code must not count ticks.
- `SpawnStatus` is defined here but its variants are validated against M2-012's state machine; a
  change after that issue lands is a small edit, not a redesign.
- Decision refs: D12 (per-build data), [ADR-0012](../decisions/0012-game-builds.md), layering
  rules 2 and 4 ([architecture.md](../architecture.md#layering-rules)).
