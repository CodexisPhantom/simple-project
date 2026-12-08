# Native scan over `.pdata` in `sixm-gta6`

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-002, M1-004
- Budget: none

## Context

The image has no native table; natives are found by reading the code
([game-adapter.md §8](../game-adapter.md#8-native-table-scan)). The algorithm is ViceHook's, ported to
Rust with its constants in build data `[scan]`: walk `RUNTIME_FUNCTION[]` from the exception
directory, find `cmp dword [rcx+10h], 0` in each function, follow the first `js` out of line, read
`mov r64, imm64` in the cold block, and bind id to handler. A second sighting of an id unbinds it.
M1-002 proved the count (6,820 of 6,829) and the timing on the real image; this issue is the
production shape with the synthetic-image unit tests the M2 exit names, and it is the only place that
turns a native id into a callable address.

## Scope

- `crates/adapters/gta6/src/scan.rs`: `ScanParams`, `Bindings` (`get`, `bind`, `len`), the scan
  itself, `.text` and `.pdata` range checks, duplicate unbinding.
- `crates/adapters/gta6/src/error.rs`: the refusal variants (`ScanIncomplete`, `RequiredNativeMissing`).
- `crates/adapters/gta6/benches/scan_cold.rs`: the `scan_cold` benchmark over a synthetic 40 MB image.
- `crates/adapters/gta6/src/natives.rs`: name-to-handler resolution over `Bindings` plus the required
  names check (carrier, frame gate, thread probe).

## Out of scope

- Calling natives: M2-007.
- The image view and identity: M2-003.
- The in-game native dump used by `build-diff`: M2-016.
- Tuning the `[scan]` constants against a new build: a data edit, not code.

## Acceptance criteria

- `cargo test -p sixm-gta6` includes the synthetic-image cases of
  [game-adapter.md §6](../game-adapter.md#6-tests) as one test each: `skips_short_function`,
  `skips_entry_outside_text`, `binds_a_valid_entry`, `follows_js_rel8`, `follows_js_rel32`,
  `reads_mov_r64_imm64_48_b8`, `reads_mov_r64_imm64_49_bf`, `duplicate_id_ends_up_unbound`,
  `cold_block_too_close_to_text_end_is_skipped`.
- `cargo bench -p sixm-gta6 --bench scan_cold` reports `scan_cold` ≤ 50 ms (*initial*) on the 40 MB
  synthetic image, and the measured number is written into
  [game-adapter.md §8](../game-adapter.md#8-native-table-scan).
- `min_bound_natives` (6,800) and the three required names are checked before the first detour; a
  scan below either returns an error naming the count or the missing native, and no detour is
  installed.
- In game, the log line reports the bound count and the scan time on larp, larp-amd and ReVictory;
  recorded as an M2 entry in [game-adapter.md §6](../game-adapter.md#6-tests).
- `cargo clippy -p sixm-gta6 --all-targets -- -D warnings` is clean with `// SAFETY:` documentation on
  every raw-pointer read.

## Notes / references

- No D15 budget applies: the scan runs on the worker thread before the first detour and never on the
  1 ms client frame. The 50 ms target is a startup number from
  [game-adapter.md §8](../game-adapter.md#8-native-table-scan) and is not in
  [performance.md](../performance.md).
- The scan is pure over a byte slice plus section ranges, so it needs no game to run: the unit tests
  build the fake `.pdata` array and the fake handlers in memory.
- Open question: how many `.pdata` entries 1.0.2.1 has, and whether `min_bound_natives` should track
  `expected_natives` per build. M1-002 supplies the count; the number goes into build data.
- Decision refs: [ADR-0012](../decisions/0012-game-builds.md), [ADR-0022](../decisions/0022-build-identity.md),
  D12, R8.
