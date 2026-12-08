# `xtask build-diff`: compare two build data files and report moved signatures

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/xtask, area/sixm-gta6, type/feature
- Size: S
- Depends on: M2-002, M2-006
- Budget: none

## Context

R8's mitigation is a diff, not a debugging session: when a new game build appears, the engineer needs
the changed natives, the changed scan constants and a skeleton file to fill
([game-adapter.md §17](../game-adapter.md#17-build-diff-tool-r8), [risks.md](../risks.md)).
`cargo xtask build-id <game_scarlett_master.exe>` computes the same identity offline, so a build file
can be prepared before the game runs under a layer.

The TOML-against-TOML path needs no game and therefore runs in CI; the dump path is a developer tool
that reads two native dumps produced in game.

## Scope

- `xtask/src/build_diff.rs`: aggregate `cargo xtask build-diff <old.toml> <new.toml> [--dump <dir>]
  [--allow-missing]`, the per-native verdict (`same`, `id changed`, `missing`, `new in dump`), the
  changed `[scan]` numbers, RVAs, task type hashes and offsets, the `to measure` skeleton output, and
  the exit code.
- `xtask/src/main.rs`: the `build-id` and `build-diff` commands.
- `crates/adapters/gta6/src/natives.rs`: the developer-mode native dump (id to RVA per bound native),
  written only when developer mode is on.

## Out of scope

- Anything that fetches a new game build or a new image.
- Automating the fill of the new file from a dump: the diff is a starting point, not a generator.
- The launcher's version reporting: M5.

## Acceptance criteria

- `cargo test -p xtask` includes `diff_reports_same_changed_missing_and_new` over two fixture TOML
  files, `exit_code_is_one_when_a_called_native_disappears`, `allow_missing_makes_it_zero`,
  `skeleton_is_all_to_measure` and `scan_and_offset_changes_are_listed`.
- `cargo test -p xtask` includes `build_id_matches_the_loader` on a synthetic PE: the offline id equals
  the id `sixm-gta6` computes from the same bytes, which is the property that makes the tool useful.
- `cargo run -p xtask -- build-diff data/builds/<a>.toml data/builds/<b>.toml` runs in CI with no game
  and no Windows target, so the job is portable.
- In game with developer mode on, the native dump is written and the `--dump` path consumes it,
  reporting every bound native's RVA; with developer mode off no file is written (checked by running
  both ways and listing the directory).

## Notes / references

- Open question: the dump's path and format have no module in the plan; "in game by `sixm-gta6`'s debug
  dump" is all [§17](../game-adapter.md#17-build-diff-tool-r8) says. Proposal: the configured data
  directory, one line `name id rva`, versioned by the build id in the filename. The owner should add a
  `debug_dump` path to [game-adapter.md §1](../game-adapter.md#1-crates-and-modules) so the next
  reader finds it.
- The exit code is the contract: CI runs the diff of the committed file against the skeleton of the new
  build and fails when a native the client calls is gone.
- Decision refs: R8, D12, [ADR-0012](../decisions/0012-game-builds.md).
