# Stale DLL detection across all mods folders

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: S
- Depends on: M5-003, M5-010
- Budget: none

## Context

The layer's loader skips duplicate file names across folders and the first folder wins
(`mods.rs:319-320`, `:343-345`), so a copy of our DLL left in `<root>\mods` or `<exe-dir>\mods` loads
first and silently beats the one the launcher installed
([launcher.md](../launcher.md#6-shadowing-copies), digest gotcha 3, answers-A Q15, work order row 7).
Detection therefore happens twice: the launcher scans every mods folder of the profile before it
spawns, and the DLL reports its own path and version through the status file so the launcher can
compare (the compare side is M5-007).

Blocking matters more than reporting: a shadowing copy that wins blocks Play with a dialog naming the
path, the version and the folder order. Removing it is the one documented exception to "do not touch
the layer's install" and happens only on explicit confirmation in that dialog, only for a file the
scan proved to be a SixM DLL (R5).

## Scope

- `crates/adapters/layers/src/shadow.rs`: `Shadowing { path, version, wins }`, `scan(folders)`, the
  identity check (lowercased name equals `sixm-client.dll`, or a PE version resource whose product
  name is SixM), and the `wins` decision from folder order.
- The block/warn rule: a winning copy blocks, a copy the loader will skip is a warning.
- `crates/adapters/layers/tests/shadow.rs`: fixture folders with copies in each position, a renamed
  duplicate, and a foreign DLL that only looks like ours by name.
- The pre-spawn rescan contract: the caller runs `scan` again immediately before the spawn, so a copy
  dropped between render and click cannot slip through ([launcher.md §6](../launcher.md#6-shadowing-copies)).

## Out of scope

- The scan dialog UI and the removal confirmation (M5-009 owns the screen, this issue the decision).
- Comparing the status file's `dll_path` with the installed path (M5-007).
- The per-process mutex that makes a second, renamed instance inert; `sixm-host` owns
  `Local\sixm-client-<pid>` ([game-adapter.md](../game-adapter.md)).
- Deleting anything from a mods folder without the user's confirmation.

## Acceptance criteria

- `cargo test -p sixm-layers --test shadow` runs `copies_in_three_folders_report_loader_order`: with
  one copy in each of the three folders, only the first is `wins = true` and the list is in folder
  order.
- `cargo test -p sixm-layers --test shadow` runs `renamed_copy_is_not_matched_by_name`: a
  `sixm-client (1).dll` is only reported through the identity check, never as a by-name shadow.
- `cargo test -p sixm-layers --test shadow` runs `later_folder_copy_is_a_warning` and
  `empty_folders_scan_clean`.
- `cargo test -p sixm-layers --test shadow` runs `scan_ignores_files_that_are_not_ours`: a foreign
  `sixm-client.dll` with another hash and no SixM product name is listed as not removable.
- Manual check, recorded in the M5 exit note: a 0.0.9 copy in `<root>\mods` blocks Play with path,
  version and folder order; confirming removes exactly that one file and the rescan comes back clean.

## Notes / references

- Spikes that can change this issue: M1-001 (the loader behaviour this scan predicts is assumed from
  source and confirmed against a real install there).
- The version resource read is the same gap as M5-003: no module in
  [launcher.md §1](../launcher.md#1-crates-and-modules) parses a PE version resource, so either
  `platform/windows.rs` grows it or the identity check falls back to the installed hashes only —
  open question for the owner.
- A wrong-version DLL that still wins also fails loudly at the handshake with a protocol error
  ([networking.md](../networking.md)); the launcher's scan is the first line of defence, not the only
  one.
