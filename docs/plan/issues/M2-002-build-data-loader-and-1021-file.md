# Build data TOML schema, loader and the 1.0.2.1 file

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature
- Size: S
- Depends on: M1-002, M0-002
- Budget: none

## Context

D12 and [ADR-0012](../decisions/0012-game-builds.md) put every native id, offset and task token in
`data/builds/<build-id>.toml`; [game-adapter.md §7](../game-adapter.md#7-build-data) defines the
schema, the confidence rules and a filled example for 1.0.2.1 whose `[identity]` block is
deliberately `to measure`. M1 spike 2 produces the two identity values, so this issue is the first
one that can commit a real file. `data/builds/README.md` already states the file lands with M2.

The loader is the only place that enforces two refusals: an unknown build (no file for the computed
id) and a file whose `[identity]` disagrees with the image. Both must fail loudly at load time, never
degrade to "try the newest build".

## Scope

- `crates/adapters/gta6/src/build_data.rs`: the schema types, `BuildData::parse`,
  `BuildData::load_embedded`, validation of `id` against the filename stem, the confidence rules of
  [§7.1](../game-adapter.md#71-confidence) and the identity pair check.
- `data/builds/<timestamp>-<hash16>.toml`: the 1.0.2.1 file from
  [§7.3](../game-adapter.md#73-filled-example-for-1021), with `[identity]` filled from M1 spike 2
  and every remaining `to measure` limited to `[limits]`, `[models]`, `[identity]`, `[suppression]`
  and `[environment]` (the capability slots of [§14.1](../game-adapter.md#141-single-player-state-suppression-and-environment-application)).
- `data/builds/README.md`: replace "The file format is defined in milestone M2" with a pointer to
  the committed file and the two tools (`build-id`, `build-diff`).
- `crates/adapters/gta6/src/config.rs`: `Gta6Config`'s developer override directory (embedded files
  win by default, the override only in developer mode).

## Out of scope

- Measuring `[limits]`, `[models]` or the animation identifiers: M2-012, M2-018, M2-011.
- The diff tool and the offline id computation: M2-016.
- Any consumer of the file: the scan (M2-006) and the invoker (M2-007) read it.

## Acceptance criteria

- `cargo test -p sixm-gta6` includes `parses_1021_file`, `rejects_to_measure_in_a_native_field`
  (a native `id`, `args_cells` or `returns_cells` set to `to measure`), `rejects_mismatched_identity`
  (timestamp matches, hash differs), `rejects_unknown_schema` (`schema = 2`), `rejects_missing_carrier`
  (`[tick] carrier` absent) and `rejects_id_stem_mismatch` (`id` not equal to the filename stem).
- `cargo test -p sixm-gta6` includes `to_measure_is_allowed_in_limits_models_identity`, so a file
  that is honest about what is unmeasured still loads; the same test asserts `to measure` is allowed
  in `[suppression]`/`[environment]` slots and rejected in a `[natives]` entry that a slot resolves to.
- `load_embedded(identity_of_1021)` returns the file and `load_embedded(<other id>)` returns
  `Error::UnknownBuild`, logged once with the computed identity.
- The committed 1.0.2.1 file's `[identity]` matches the values M1-002 records in
  [game-adapter.md §6](../game-adapter.md#6-build-identity-and-refusal); the issue's PR states the
  spike section it copied from.
- `cargo xtask` needs nothing new to read the file; `serde`/`toml` are already workspace
  dependencies (otherwise add them to `[workspace.dependencies]`).

## Notes / references

- Open question: the file is ~8 KiB by estimate
  ([game-adapter.md §3](../game-adapter.md#3-data)) and `include_str!`-embedded in the DLL. If the
  real file grows past roughly 64 KiB once model keys and limits are filled, the embedded copy
  starts to matter for B3 (≤ 150 MB) only marginally, but it is worth recording the real size here.
- `[natives]` entries carry `source` paths into `third_party/vicehook/sdk/inc/natives.h`; those paths
  are references for reviewers, never `include!`d.
- Decision refs: D12, [ADR-0012](../decisions/0012-game-builds.md),
  [ADR-0022](../decisions/0022-build-identity.md).
