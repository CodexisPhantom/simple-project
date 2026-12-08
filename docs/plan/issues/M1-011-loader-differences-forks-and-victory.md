# Spike 11: loader differences in larp forks and VIctory

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-layers, type/spike, platform/windows
- Size: M
- Depends on: M1-001
- Budget: none

## Context

The plan supports larp and its forks first and VIctory second (D2), and the launcher decides everything
from a profile: which executable to start, which argv makes the loader run, which folders it loads from,
and how to tell the forks apart. The digest reads source, not release binaries: larp-amd runs its mods
loader only for `run --execute` and has no `LARP_HOST_NAME` and no `winmm.dll` proxy
(`third_party/larp-amd/apps/larp/src/main.rs:216-220`), ReVictory ships one executable that starts the
game through `self run --execute` (`third_party/ReVictory-RDNA3/apps/larp/src/launcher.rs:488-496`), and
victory-bogdy in this checkout has no loader and refuses host DLLs outside `System32`
(`third_party/victory-bogdy/runtime/crates/victory-hle/src/host.rs:103`, `:133`). The released VIctory
V1.3/V1.4 may ship a `mods\` folder (`third_party/victory-bogdy/CHANGELOG.md:16-20`, `:61`, `:63`),
which nobody has looked at. That is Q5 of [answers-A.md](../../bootstrap/answers-A.md) and R12.

## Scope

- `crates/adapters/layers/src/layer.rs`, `profile.rs`: the `LayerProfile` fields the evidence fills —
  executable, argv, mods folders in loader order, install folder, fingerprint evidence.
- `crates/adapters/layers/src/locate.rs`: `Environment` to `ModsFolders` and exe candidates, per profile.
- `crates/adapters/layers/src/detect.rs`: fingerprint scoring and the one-unique-match rule, driven by
  real install folders rather than fixtures, for the evidence collection.
- `data/layers/larp.toml`, `data/layers/larp-amd.toml`, `data/layers/revictory.toml`,
  `data/layers/victory.toml`: the profile files, filled with what the runs show
  ([ADR-0026](../decisions/0026-layer-data.md)).
- Evidence collection per release, written down rather than coded: exact argv that runs the loader,
  whether a duplicate `.dll` in two folders is skipped by name, `LARP_NO_MODS` handling, presence or
  absence of a `winmm.dll` proxy, `launcher.cmd` / `options.ini`, `README-LINUX.txt`, state folders, a
  PE version resource, and any uninstall registry key.
- For VIctory: an inspection of the released V1.3/V1.4 build — its file set, its config, and whether
  anything loads a DLL from a folder we could write to. No installation attempt.

## Out of scope

- The launcher application, its screens, install and update logic: M5.
- Any DLL planting, proxy DLL or `CreateRemoteThread` for VIctory: rejected by the layer's own rule and by
  R5; the verdict is "detected, unsupported" if there is no loader.
- The VIctory host profile implementation: M10-004, and only if this spike finds a loader.
- Running the released VIctory build beyond establishing its loader behaviour.

## Acceptance criteria

- For each of larp, larp-amd and ReVictory: a recorded run stating the exact argv that runs the mods
  loader, that `sixm-client.dll` (from [M1-001](M1-001-dll-loaded-by-larp-minidump.md)) is loaded from the
  documented install folder, and the loader order actually observed with two probe DLLs of the same name
  in two folders. Written into [game-adapter.md §4](../game-adapter.md#4-host-profiles) and
  [launcher.md §3](../launcher.md#3-the-layers-we-support).
- **Fingerprint evidence** per release recorded in [launcher.md §4](../launcher.md#4-detection): version
  resource present or absent, marker files present or absent, and the resulting unique-match verdict for
  larp versus larp-amd. If neither separates them, that is written down and the question goes to
  [launcher.md open question 1](../launcher.md#open-questions) as unresolved.
- The four `data/layers/*.toml` files parse, every field is either backed by the evidence above or
  carries a `to measure` marker, and `cargo test -p sixm-layers` includes
  `profile::tests::parses_every_shipped_profile`.
- VIctory: a recorded verdict, one of "loader present at `<path>`, folders `<list>`" or "no loader in the
  release; VIctory stays unsupported". Either way the launcher's list entry is justified by the record,
  and [game-adapter.md §4](../game-adapter.md#4-host-profiles)'s `victory` row is updated (R12 closed or
  carried to M10).
- Written result: a "Spike 11 result" subsection in [game-adapter.md §4](../game-adapter.md#4-host-profiles)
  and [launcher.md §3](../launcher.md#3-the-layers-we-support), the four profile files, plus
  [ADR-0002](../decisions/0002-runtime-layers.md) and [ADR-0026](../decisions/0026-layer-data.md)
  confirmed or amended in their Status lines. Answers Q5 of
  [answers-A.md](../../bootstrap/answers-A.md), [launcher.md open question 1](../launcher.md#open-questions)
  and open question 13 of [game-adapter.md](../game-adapter.md#open-questions).

## Notes / references

- This spike reads and runs released binaries; it may not modify a layer's install. A probe DLL that
  prints and exits is the instrument, not an installation (R5).
- This issue creates `crates/adapters/layers` a milestone early: the profile files are the artifact,
  and a profile that cannot parse is not evidence. The `install` feature stays off, so nothing that
  writes files or starts processes exists yet.
- The evidence decides profile data only. If a fork needs code, that is a new host profile in
  [game-adapter.md §4](../game-adapter.md#4-host-profiles), and a new crate only if the loading contract
  differs (layering rule 4).
- Owner label: dev-a (game side owns layer knowledge,
  [launcher.md §2](../launcher.md#2-where-layer-knowledge-lives)).
- Sizing: the game-adapter work order sizes row 8 as S for the VIctory half alone; the three-layer
  evidence collection and the fingerprint verdicts make this M.
