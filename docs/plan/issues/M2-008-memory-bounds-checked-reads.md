# Memory module: bounds-checked reads

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-002, M1-004
- Budget: B1 (≤ 1 ms per frame)

## Context

`sixm-gta6::memory` is the only reader of game memory, and it exists because stable Rust has no SEH
and unwinding through foreign frames is undefined behaviour
([ADR-0020](../decisions/0020-fault-policy.md), [game-adapter.md §13](../game-adapter.md#13-faults)).
Every read checks that the range lies inside the game image or inside a region `VirtualQuery` reports
committed and readable, with the answer cached per 64 KiB region; guard, `PAGE_NOACCESS` and
write-only regions are rejected; a bad read is `Error::BadRead { at, len }`, logged once per site.

The callers are the pointer chains of the spawn machine (M2-012) and the script-program lookup
(`program.rs`), both on the client tick, which is why the region cache is a hot path and not an
optimisation: without it every chain walk pays a `VirtualQuery`.

## Scope

- `crates/adapters/gta6/src/memory.rs`: `read_u64`, `read_array<const N>`, `read_bytes`,
  `region_readable`, the per-64 KiB region cache, `BadRead`.
- `crates/adapters/gta6/src/raw/mod.rs`: the `VirtualQuery` declaration and thin safe wrapper.
- `crates/adapters/gta6/src/program.rs`: the TLS slot scan, script program, type-token lookup and
  strong-handle resolution, reading only through `memory`.

## Out of scope

- Any fault recovery: there is none ([ADR-0020](../decisions/0020-fault-policy.md)).
- The minidump path for genuine faults: M2-015.
- The spawn state machine itself: M2-012, which consumes `program.rs` and `memory.rs`.

## Acceptance criteria

- `cargo test -p sixm-gta6` includes `read_inside_the_image_succeeds`,
  `read_outside_any_region_returns_bad_read` (with `at` and `len` in the error),
  `guard_page_is_rejected`, `write_only_region_is_rejected`,
  `region_cache_hit_skips_virtual_query` (a counting fake of the query wrapper), and
  `cache_entry_is_invalidated_by_a_different_protection` — all with a synthetic region table, no game.
- `cargo test -p sixm-gta6` includes `bad_read_logs_once_per_site`: the same failing site inside a
  loop produces one error event, not one per call.
- `cargo test -p sixm-gta6` includes `program_lookup_returns_none_for_an_absent_type_hash` and
  `strong_slot_resolution_rejects_an_out_of_range_handle`.
- In game, a deliberately bad pointer inserted in a developer-mode build produces one `BadRead` log
  line and the client keeps running (the fault paths exercised in game, per
  [game-adapter.md work-order row 13](../game-adapter.md#5-work-order)).
- The region-cache read path is measured inside `cargo bench -p sixm-gta6 --bench invoker_call`,
  criterion group `program_resolve_strong`, and stays inside B1's per-frame share; the number is
  recorded in [game-adapter.md §13](../game-adapter.md#13-faults).

## Notes / references

- No criterion bench file for memory reads exists in
  [game-adapter.md §1](../game-adapter.md#1-crates-and-modules) (the `benches/` list is
  `invoker_call.rs`, `scan_cold.rs`, `spawn_step.rs`), which is why this issue measures through the
  `program_resolve_strong` group. Open question for the owner: add `benches/memory_read.rs` to that
  tree, or keep the measurement inside the two existing benches.
- `read_bytes` is in [game-adapter.md §13](../game-adapter.md#13-faults) but not in the `memory.rs`
  interface list of [§2](../game-adapter.md#2-public-interfaces); the issue provides it for the
  spawn task and states the discrepancy in the PR.
- Decision refs: [ADR-0020](../decisions/0020-fault-policy.md), D3, R2.
