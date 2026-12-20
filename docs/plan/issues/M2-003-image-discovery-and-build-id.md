# Image discovery and build id in `sixm-host`

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-001, M1-002, M0-001
- Budget: none

## Context

Mods load before the game image is mapped and under the loader lock
([research/third-party.md](../research/third-party.md#gotchas) gotcha 1), so the worker polls. The
selection rule is content, not name: the CodeView `RSDS` record naming `game_scarlett_master.pdb`
plus the 64 MiB sanity check ([ADR-0022](../decisions/0022-build-identity.md),
[game-adapter.md §5](../game-adapter.md#5-image-discovery)). The build id is the PE
`TimeDateStamp` plus SHA-256 over the headers and the CodeView payload, because the layer patches
`.text` ([ADR-0022](../decisions/0022-build-identity.md),
[game-adapter.md §6](../game-adapter.md#6-build-identity-and-refusal)). M1-002 proved the approach
with throwaway code on three layers; this issue is the production shape plus the fake-PE unit tests
the M2 exit names.

## Scope

- `crates/adapters/host/src/image.rs`: module enumeration through `ffi`, the candidate loop, the
  100 ms × 6000 poll budget, the timeout path (log, inert).
- `crates/adapters/gta6/src/image.rs`: the `Image` view (base, size, sections, headers, CodeView
  record) with every read through the bounds-checked path of M2-008.
- `crates/adapters/gta6/src/identity.rs`: `BuildId::compute`, `BuildId::stem`.
- `crates/adapters/host/src/attach.rs`: wire discovery into the worker sequence.

## Out of scope

- The scan (M2-006), the build data lookup itself (M2-002), the refusal's status-file line (M2-017).
- Creating a dummy device or swap chain: forbidden by [ADR-0019](../decisions/0019-present-hook.md).
- VIctory: its loader is unknown until M1-011, and it stays M10.

## Acceptance criteria

- `cargo test -p sixm-gta6` includes the synthetic-image cases of
  [game-adapter.md §6](../game-adapter.md#6-tests) as one test each: `picks_the_codeview_match`,
  `rejects_candidate_below_64_mib`, `hint_only_candidate_still_needs_the_size_check`,
  `rejects_truncated_headers`, `rejects_rsds_outside_the_image`, `rejects_pdb_path_without_nul`,
  `ignores_wrong_suffix`, `matches_pdb_suffix_case_insensitively`, `largest_eligible_candidate_wins`.
- `cargo test -p sixm-host` includes `discovery_times_out_to_an_owned_error` over a module list that
  never matches, and `duplicate_candidate_is_dropped` for the same image listed twice.
- `cargo test -p sixm-gta6` includes `identity::tests::headers_hash_covers_the_section_table` and
  `identity::tests::headers_hash_ignores_text` (same headers, mutated `.text` bytes, same id).
- In game, one client run per layer (larp, larp-amd, ReVictory) logs the same
  `timestamp/<hash16>` and writes `image_found` to the status file; recorded as an M2 entry in
  [game-adapter.md §6](../game-adapter.md#6-tests).
- An unknown image logs one error line carrying the computed identity and the list of builds we do
  have, and installs no detour
  ([game-adapter.md flow 4.2](../game-adapter.md#4-flows)).

## Notes / references

- The 64 MiB threshold is *initial, tune in M2*
  ([game-adapter.md §5](../game-adapter.md#5-image-discovery)); the tuned value goes into the build
  data file's `[identity] image_size_min`, not into code.
- Open question ([game-adapter.md OQ12](../game-adapter.md#open-questions)): whether layer module
  names need hints at all is M1-002's answer; a hint can only add a candidate, never win.
- `image.rs` in `sixm-host` and `image.rs` in `sixm-gta6` are deliberately different files: the host
  enumerates modules through Win32, the adapter parses an image. The host passes a `GameImage`.
- Decision refs: [ADR-0022](../decisions/0022-build-identity.md), D12, R8.
