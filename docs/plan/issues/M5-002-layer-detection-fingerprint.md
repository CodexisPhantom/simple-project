# Layer detection: fingerprint scoring and the ambiguity rule

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional
- Size: M
- Depends on: M1-011, M5-010
- Budget: none

## Context

Detection has two inputs, the folder the user picks and what is in it
([launcher.md](../launcher.md#4-detection), work order row 3). No registry lookup: nothing in the
digest shows a layer registering itself, so reading the registry would be a guess. Detection
scores each profile on its declared evidence and applies one rule: exactly one profile matches, else
ask the user. A tie is never broken by a heuristic, because the wrong profile installs a DLL into a
folder the other layer may not load and starts the wrong executable with the wrong arguments.

This is the hardest correctness problem in the launcher: larp and larp-amd share `larp.exe` and all
three folders, so the name is not evidence; the file set is
([research/third-party.md](../research/third-party.md), `third_party/larp-amd/docs/setup-and-quickstart.md:11`).
VIctory is detected and reported unsupported, never installed
([launcher.md](../launcher.md#3-the-layers-we-support), R12).

## Scope

- `crates/adapters/layers/src/detect.rs`: `Detection` (`Identified` | `Ambiguous` | `Unknown`),
  `detect(root, env)`, `digest(root)`, `candidate_roots(env, remembered)`, and the bounded scan
  (initial: 4 directory levels, 2 s wall clock).
- Fingerprint scoring over the profile's `[fingerprint]` fields: `files_any`, `files_none`,
  `dirs_any`; `version_resource` stays unused until M1-011 turns it into a fact.
- Candidate roots: `<ProgramFiles>`, `<ProgramFiles(x86)>`, `%LOCALAPPDATA%\Programs`, the profile's
  `Desktop` and `Downloads`, and the roots remembered in config; a candidate with no profile
  executable is dropped before scoring.
- Unsupported verdict: a match on the VIctory profile returns `Identified(Victory)` and the caller
  refuses to install.
- `crates/adapters/layers/tests/detect.rs` with temp-dir fixture trees.

## Out of scope

- Persisting the chosen layer and its fingerprint (M5-011).
- The "unknown layer, report it" screen and the ambiguity dialog (M5-009).
- Build identity of the game image (`M2-003`); this fingerprint is about the layer's folders.
- Registry-based detection: rejected in the plan; M1-011 can only add a `[fingerprint]` field.

## Acceptance criteria

- `cargo test -p sixm-layers --test detect` runs `larp_and_larp_amd_are_told_apart_by_the_file_set`:
  two fixture trees with the same executable and folders, differing only in `winmm.dll` and
  `launcher.cmd`/`options.ini`, produce `Identified(Larp)` and `Identified(LarpAmd)`.
- `cargo test -p sixm-layers --test detect` runs `two_matching_profiles_return_ambiguous` and
  `no_executable_returns_unknown` (work order row 3).
- `cargo test -p sixm-layers --test detect` runs `victory_is_identified_and_marked_unsupported`: a
  tree with `victory-amd.exe` yields `Identified(Victory)` and the profile's `mods_loader = false`.
- `cargo test -p sixm-layers --test detect` runs `scan_is_bounded`: a fixture with a matching layer at
  depth 5 is not offered, and a scan over a wide tree returns within the 2 s budget on the test
  machine, with the measured time printed by the test.
- `cargo test -p sixm-layers --test detect` runs `digest_is_stable_across_runs`: two digests of the
  same tree compare equal and a single added marker file changes it.
- Manual check, recorded: the candidate list for this machine names the folders that exist and drops
  the ones without a layer executable; no registry read appears in the code (review).

## Notes / references

- Spikes that can change this issue: M1-011. It answers whether the releases embed a version resource
  and whether larp-amd ships `winmm.dll`, which is the whole fork-versus-upstream rule
  ([launcher.md open questions 2 and 9](../launcher.md#open-questions)).
- The 4-level and 2 s bounds are initial values tuned here
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)); the issue records the measured
  scan time for a large drive in the M5 exit note.
- A fingerprint that matches nothing must list what was looked for, so the user can report the layer
  ([launcher.md §4 flows](../launcher.md#4-flows)).
- Reading a version resource needs a PE reader; no module in
  [launcher.md §1](../launcher.md#1-crates-and-modules) owns one. Until M1-011 says whether a version
  resource exists, detection works without it — open question if it turns out to be needed.
