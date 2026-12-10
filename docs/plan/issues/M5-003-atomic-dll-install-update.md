# Atomic DLL install, update and uninstall

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M5-010, M5-015
- Budget: none

## Context

The launcher puts `sixm-client.dll` into the layer's per-user mods folder and nothing else
([launcher.md](../launcher.md#5-installing-the-client-dll), D2, work order row 5). The replace must
survive a loader that runs mid-install, a game that is already running, and an antivirus handle:
write `sixm-client.dll.part` (a name the loader skips, `mods.rs:299-301`), flush, hash, then
`ReplaceFileW` so the previous file survives as `sixm-client.dll.old` — the rollback target — or
`MoveFileExW(MOVEFILE_REPLACE_EXISTING)` when there is no target yet.

Three failure shapes are the whole difficulty: a locked target (`ERROR_SHARING_VIOLATION` 32,
`ERROR_ACCESS_DENIED` 5, `ERROR_USER_MAPPED_FILE` 1224), a hash mismatch after the write, and an
uninstall that must remove only files provably ours.

## Scope

- `crates/adapters/layers/src/install.rs` (feature `install`): `Installed`, `InstallPlan` (`target`,
  `staged`, `backup`), `plan`, `install`, `revert`, `uninstall`.
- `crates/adapters/layers/src/platform/windows.rs`: `ReplaceFileW` / `MoveFileExW` wrappers, the
  retry ladder (3 attempts, 250 ms apart, then a report with the path and the OS error code), and
  the identity checks uninstall needs (file name case-insensitive match plus the installed SHA-256).
- `crates/adapters/layers/tests/install.rs`: temp-dir integration covering install, reinstall,
  rollback, uninstall and a locked target simulated by an open handle.
- The install-folder creation path: create `%LOCALAPPDATA%\larp\mods` when its parent exists (a
  per-user folder, not a layer file).
- Folder ACL rules (launcher.md §5): created folders keep the default per-user ACL and are never
  made world-writable; an existing install folder another user can write to is refused before any
  write, with the path named. The launcher never requests elevation to work around a refusal.
- Re-verification at install time: the staged file's hash is recomputed from the same open handle
  immediately before the rename, closing the window between M5-012's download check and this
  install (launcher.md §5); `create_new` staging never follows a symlink at the `.part` path.

## Out of scope

- Downloading the artifact, its size and hash check against the manifest (M5-012); this issue takes
  an already verified `Artifact`.
- The running-process gate that blocks an install before it starts (`ProcessProbe` is M5-015); this
  issue consumes the gate's error.
- Shadow scan and the removal dialog (M5-004).
- The CEF bundle placement ([launcher.md §8](../launcher.md#8-cef-bundle)); the launcher installs
  it via M5-012, M7-002 owns its layout contract.
- Touching anything else in the layer's install: never a layer file, never `System32`.

## Acceptance criteria

- `cargo test -p sixm-layers --features install --test install` runs
  `install_reinstall_rollback_uninstall` against a temp folder: the target ends with the artifact's
  bytes, a reinstall leaves `sixm-client.dll.old`, `revert` restores the old bytes, `uninstall`
  removes both.
- `cargo test -p sixm-layers --features install --test install` runs
  `hash_mismatch_leaves_target_untouched`: a corrupted artifact aborts before the rename and the
  original target is byte-identical afterwards.
- `cargo test -p sixm-layers --features install --test install` runs
  `staged_file_swapped_after_verification_is_refused`: bytes replaced between the download-time
  check and `install` fail the re-hash and the target is untouched; and
  `world_writable_install_folder_is_refused` for the ACL rule above.
- `cargo test -p sixm-layers --features install --test install` runs
  `locked_target_retries_then_reports`: with an open handle on the target the call retries three
  times 250 ms apart (>= 750 ms measured), fails with the path and the OS error code, and leaves no
  `.part` file behind.
- `cargo test -p sixm-layers --features install --test install` runs
  `staged_name_is_not_a_loadable_extension`: the staged file never ends in `.dll` or `.asi`.
- `cargo test -p sixm-layers --features install --test install` runs
  `uninstall_keeps_files_that_are_not_ours`: a foreign `sixm-client.dll` with a different hash and no
  SixM product name survives uninstall, and is listed as skipped.
- Manual check, recorded in the M5 exit note: install into `%LOCALAPPDATA%\larp\mods` on this machine
  with the game closed, then with the game open (blocked with "close larp.exe first" and the pid).
- `cargo test -p sixm-layers` without the feature still builds and links no Windows file API.

## Notes / references

- Spikes that can change this issue: M1-001. It confirms that a DLL in `%LOCALAPPDATA%\larp\mods` is
  loaded at all, which is the folder this issue installs into.
- Uninstall removes files "provably ours": name match plus a SixM product name in the PE version
  resource or a SHA-256 the launcher installed. The PE-version-resource reader has no home in the
  module tree — open question, same gap as M5-004.
- Removing a file from a layer's own mods folder is the single documented exception to "do not touch
  the layer's install", and it belongs to the shadow dialog (M5-004, R5). Uninstall only touches the
  folder we installed into.
- Single instance and the process probe are M5-015; without them two launchers can run the
  `.part`/`.old` dance twice (Kerosene's duplicated-plugin lesson,
  `third_party/Kerosene/src/instance.cpp:10-14`, digest gotcha 17).
