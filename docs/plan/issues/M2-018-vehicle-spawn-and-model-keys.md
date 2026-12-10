# Vehicle spawn on the same machine, 64-bit model keys

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: S
- Depends on: M2-012, M1-005, M2-002
- Budget: B1 (≤ 1 ms per frame; ≤ 10 µs per poll iteration, initial)

## Context

The vehicle create native is the same asynchronous shape as the ped one — 14 cells, a task type token
from the calling program, a pin, a status byte at `+0x12` and a 16-byte entity at `+0x28` — with a
different native, template and task type hash
([game-adapter.md §7.3](../game-adapter.md#73-filled-example-for-1021),
[§14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines)). The one trap is the model
key: it is 64-bit, and the reference SDK truncates it to 32, which would silently spawn the wrong
vehicle (digest gotcha 12). This issue finishes the frozen "spawn state machine for peds and vehicles"
by adding the vehicle half and pinning the model-key width down with a test.

## Scope

- `crates/adapters/gta6/src/spawn.rs`: `spawn_vehicle`, the vehicle template and task type hash from
  build data `[spawn.vehicle]`, the shared `SpawnTask` with a per-kind payload.
- `crates/adapters/gta6/src/models.rs`: `ModelKey` as a 64-bit value with request and release, and the
  `[models]` lookup.
- `crates/adapters/gta6/src/world.rs`: `World::spawn_vehicle`.
- `data/builds/<id>.toml`: `[models] sultan` and `police` measured instead of `to measure`. These
  measured keys are the client side of the spawn allowlist: `EntitySpawned` model ids are validated
  against build data by client-core (M4-007/M4-016), so a measured-but-wrong key is a spawn failure,
  which is why this issue records the in-game confirmation, not just the value.

## Out of scope

- Vehicles that carry remote players: seat and ownership, M4-008.
- Custom content streaming (L1).
- The ped path itself: M2-012.

## Acceptance criteria

- In game, the debug command spawns a vehicle that appears and drives, with the pin ledger back to
  zero; recorded as an M2 entry in [game-adapter.md §6](../game-adapter.md#6-tests).
- `cargo test -p sixm-gta6` includes `vehicle_model_key_above_32_bits_survives_to_the_cell` (a key with
  non-zero high bits reaches the native cell unchanged) and `truncated_model_key_is_detected`, the
  regression test for digest gotcha 12.
- `cargo test -p sixm-gta6` includes `vehicle_uses_its_own_template_and_task_type_hash` (the ped
  template is never used with the vehicle native) and `vehicle_spawn_shares_the_pin_ledger`.
- The measured `[models]` keys for the two vehicles the MVP uses are committed and the file still
  parses under M2-002's loader (`cargo test -p sixm-gta6 parses_1021_file`).
- The vehicle poll costs no more than the ped poll: `cargo bench -p sixm-gta6 --bench spawn_step` group
  `vehicle_poll` ≤ 10 µs (*initial*), same budget as M2-012.

## Notes / references

- Open question ([game-adapter.md OQ5](../game-adapter.md#open-questions)): what the vehicle `0x10100`
  flag word and the `-1.0f` at `+0x54` mean. Recorded verbatim; per-kind templates only if the game
  rejects them for some vehicle classes.
- Splitting note: the frozen issue "spawn state machine for peds and vehicles, late-pin list" covers
  work-order rows 16 and 17; row 16 stays with M2-012 (ped machine, ledger, rate limit, late list) and
  row 17 is this issue.
- Decision refs: [ADR-0021](../decisions/0021-tick-without-fibers.md), R2, R4, D12.
