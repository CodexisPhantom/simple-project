# M5 exit test: clean-account install, connect and export

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/test, status/provisional, platform/windows
- Size: M
- Depends on: M4-012, M5-001, M5-002, M5-003, M5-004, M5-005, M5-006, M5-007, M5-008, M5-009, M5-011, M5-012, M5-014, M5-016, M5-017, M5-019
- Budget: none

## Context

This issue is the M5 exit criterion
([milestones.md](../milestones.md#m5--launcher-v1)): on a clean Windows user account with larp
installed, the launcher detects larp, installs `sixm-client.dll`, detects a stale copy in another mods
folder, connects to a server by address, and exports logs and dumps as a zip. It depends on a client
worth installing, which is the recorded D1 run (`M4-012`).

The run is scripted so it can be repeated after a layer update or a manifest change, and its numbers
replace the "initial, tune in M5" entries in
[launcher.md §13](../launcher.md#13-numbers-in-this-document): candidate scan 4 levels / 2 s, status
poll 250 ms, lock retry 3 x 250 ms, launch-file freshness 120 s, manifest fetch 10 s / 2 attempts,
`--apply-update` wait 30 s, RSS at or below 80 MB, interactive window in 1 s or less.

## Scope

- A written runbook for the scenario, with the exact steps, the fixture layer, and the failure paths
  that must be observed at least once (unknown layer, VIctory, a shadowing copy, a refused protocol
  version, a crash).
- The run itself on a clean Windows user account, from a fresh profile with no SixM config and no
  `%LOCALAPPDATA%\SixM\` directory.
- The record: what was observed per step, the measured numbers, and every deviation with its issue id.
  It lives in [launcher.md](../launcher.md) (the §13 status column and a short result paragraph), not
  in a new document.
- The measured Play-to-first-connect interval, which
  [security.md](../security.md#open-questions) open questions 3 and 4 need for the ticket lifetime.

## Out of scope

- Fixing what the run finds: each failure becomes its own issue or a comment on the existing one.
- The D1 netcode exit test itself (`M4-012`).
- Linux, Proton and VIctory runs (M10).
- Server browser, login and licensing flows (M8).

## Acceptance criteria

- The scenario passes end to end on a clean account and is recorded: the launcher detects larp and
  writes `layer.id`, `layer.root` and the fingerprint to `config.toml`; `sixm-client.dll` lands in
  `%LOCALAPPDATA%\larp\mods` with a hash equal to the manifest; a stale copy in `<root>\mods` blocks
  Play with the path and the version; a `sixm://<host>:<port>` link connects and Home shows
  `phase = in_game` with `server_state = connected`; the export produces a zip that opens and passes
  the privacy pass (no token, password or license key in plain text).
- The negative cases are observed once each and recorded: an unknown folder, a VIctory folder
  (detected, unsupported, nothing written), a malformed `sixm://` address (nothing spawned), a server
  with a different protocol version (refusal with the reason), and a crash producing a dump inside the
  export.
- Every number in [launcher.md §13](../launcher.md#13-numbers-in-this-document) has a measured value or
  a stated reason why it is unchanged, and the table's status column no longer reads "initial, tune in
  M5" for the rows measured here.
- The Play-to-first-connect interval is recorded in milliseconds and quoted in the M5 exit note, with a
  pointer added under [security.md](../security.md#open-questions) open question 4.
- `cargo xtask layering`, `cargo clippy --workspace --all-targets -- -D warnings` and the two
  `sixm-layers` test invocations (with and without `--features install`) are green on the day of the
  run.

## Notes / references

- Spikes that can change this issue: M1-001, M1-002, M1-006, M1-008, M1-011, M1-012. Every one of them
  can turn a step of this run into a different step: the layer that loads us, the identity the game
  build row shows, whether a relay is needed, whether CEF ships, the argv per release, and whether a
  Proton client is possible at all.
- The exit criterion is quoted from [milestones.md](../milestones.md#m5--launcher-v1); if the owner
  changes it, this issue's acceptance criteria change with it.
- launcher.md itself says the manual in-game checks are "recorded in the M5 exit note"
  ([launcher.md §6](../launcher.md#6-tests)); no such file exists in the plan today, so this issue
  defines it as the §13 update plus a result paragraph in launcher.md. If the owner prefers a separate
  `docs/plan/m5-exit.md`, that is a documentation decision, not a code change.
- The stale-copy step deliberately plants a copy in a folder the user owns; it is the one step that
  writes into a layer install, and it happens only with the dialog's confirmation (R5).
