# Spike 2: image discovery, build id and native scan

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-gta6, area/sixm-host, type/spike, platform/windows
- Size: M
- Depends on: M1-001
- Budget: none

## Context

Every native id, offset and task token SixM uses is looked up from build data selected by a build id
(D12). Two halves of that have never run: selecting the game module by content instead of by name, and
finding the native table by reading code because the image has none
([game-adapter.md §5](../game-adapter.md#5-image-discovery), [§6](../game-adapter.md#6-build-identity-and-refusal),
[§8](../game-adapter.md#8-native-table-scan)). Layers map the image under different module names
(`third_party/vicehook/src/core.cpp:105-133`) and larp patches the mapped `.text`
(`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), which is why the identity is the PE
`TimeDateStamp` plus a hash over the headers and the CodeView record and not a hash of the image
([ADR-0022](../decisions/0022-build-identity.md), Q13 in [answers-A.md](../../bootstrap/answers-A.md)).

This is R8's earliest mitigation: if the selection rule does not hold on a fork, no later work is safe.

## Scope

- `crates/adapters/host/src/image.rs`: `EnumProcessModules`, the `RSDS` CodeView match on the
  `game_scarlett_master.pdb` suffix (ASCII case-insensitive), the profile name prefixes as hints only,
  the 64 MiB floor, the largest-candidate rule, the 100 ms × 6000 retry loop.
- `crates/adapters/gta6/src/image.rs`: the `Image` view (base, size, sections, headers, CodeView).
- `crates/adapters/gta6/src/identity.rs`: `BuildId` = timestamp + SHA-256 of
  `e_lfanew .. OptionalHeader.SizeOfHeaders` + CodeView GUID and age.
- `crates/adapters/gta6/src/build_data.rs`: the minimum loader needed to read one file, reject a
  `to measure` in a required field, and refuse an unknown build with one log line and a status file.
- `crates/adapters/gta6/src/scan.rs`: the `.pdata` walk with the `[scan]` constants (probe window 80,
  branch window 16, `js` rel8 and rel32, cold block 24, id window 14), the id-to-handler map, and the
  unbind-on-second-sighting rule.
- A temporary in-game dump of the bound count and the three required names (`PLAYER_PED_ID`,
  `GET_FRAME_COUNT`, `GET_ID_OF_THIS_THREAD`) to the log; the durable dump mode is
  [M2-016](../milestones.md#m2--game-api--gta-vi-adapter-1021).
- The `[identity]` and `[scan]` blocks of the 1.0.2.1 file in `data/builds/`, filled from the run.

## Out of scope

- `cargo xtask build-id` and `build-diff` (`xtask/src/build_diff.rs`): M2-016.
- The full build data schema, confidence rules and the complete `[natives]` table: M2-002.
- Any detour: this issue only resolves addresses; the carrier is [M1-003](M1-003-tick-carrier-and-election.md).
- Fixing a layer's naming: a hint that does not help is recorded as a profile field, not patched.

## Acceptance criteria

- In-game on larp, larp-amd and ReVictory: the client finds one candidate, logs its module name, size and
  computed `BuildId`, and the **three `BuildId` values are identical**. Recorded in
  [game-adapter.md §5](../game-adapter.md#5-image-discovery) and [§6](../game-adapter.md#6-build-identity-and-refusal);
  a difference falsifies ADR-0022 and is written into it as an amendment.
- In-game: the scan reports the number of `.pdata` entries, the number of ids bound against the
  reference's 6,820 of 6,829, and the presence of the three required names; recorded in
  [§8](../game-adapter.md#8-native-table-scan) as the measured bound count and measured scan time.
- **Measured scan time** on 1.0.2.1 (wall clock, worker thread, reported by the log) recorded in §8
  against the `< 50 ms` initial target, and the `min_bound_natives` value re-derived from it.
- `cargo test -p sixm-gta6` includes `scan::tests::synthetic_image_binds_and_unbinds`, covering a
  duplicated id, a branch outside `.text`, a cold block too close to `.text`'s end and both `js` forms,
  so the algorithm is proven without the game ([§6 Tests](../game-adapter.md#6-tests)).
- `cargo test -p sixm-gta6` includes `identity::tests::headers_hash_ignores_text` and
  `build_data::tests::rejects_to_measure_and_unknown_schema`.
- An unknown build (a modified copied `.toml` with a wrong timestamp) makes the client refuse with one
  error line and no detour installed; checked in game and recorded in §6.
- Written result: the `[identity]` and `[scan]` blocks of `data/builds/<timestamp>-<hash>.toml` filled
  with measured values (headers SHA-256, CodeView GUID, age, entry count, scan time), the "to measure"
  list for this build shortened, and the result noted in
  [observability.md §2.3](../observability.md#23-files-rotation-retention) only if a path changed. It
  answers Q13 and open questions 11 and 12 of
  [game-adapter.md](../game-adapter.md#open-questions), and confirms or amends
  [ADR-0022](../decisions/0022-build-identity.md).

## Notes / references

- The 64 MiB floor and the module-name hints are the two values this spike can falsify first; both are
  recorded as *initial* in §5, and a fork that renames the image changes `image_name_hints` only
  (ADR-0022 consequence).
- `BuildId` must be computed from the mapped image, not from the file on disk, because that is what the
  client has; `cargo xtask build-id` (M2-016) reproduces it offline and the two must agree.
- Sizing: the game-adapter work order lists discovery as S (row 2) and the scan as M (row 3). One agent
  can run both in one M because they share the same in-game loop and one build file; if the fork runs
  dominate, split row 3 out at re-plan.
- Reading a candidate's headers goes through `crates/adapters/gta6/src/memory.rs`'s image-range check,
  because a candidate module's header block is attacker-adjacent memory
  ([ADR-0020](../decisions/0020-fault-policy.md)).
