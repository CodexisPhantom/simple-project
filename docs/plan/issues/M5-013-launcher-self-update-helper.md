# Launcher self-update through the `--apply-update` helper

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M5-001, M5-005, M5-012
- Budget: none

## Context

A running Windows image cannot be overwritten by its own process, so the launcher updates itself
through a hidden subcommand of the same binary
([launcher.md §7.4](../launcher.md#74-launcher-self-update), work order row 12). It downloads the
platform artifact for its target triple, verifies the `sha256`, stages it at
`%LOCALAPPDATA%\SixM\updates\sixm-launcher-<version><ext>`, then spawns
`--apply-update --wait-pid <our pid> --replace <staged> --target <our exe>` and exits. The helper waits
for the pid to disappear (initial 30 s), copies the staged file over the target and starts the new
launcher with the arguments it received.

Failure has to be survivable: the helper leaves the staged file in place, writes
`%LOCALAPPDATA%\SixM\updates\last-error.txt` and starts the old launcher again. No separate updater
binary, and no assumption about renaming a running image. Linux has no such constraint and its
packaging question is M10.

## Scope

- `apps/launcher/src/update_apply.rs`: the helper command — `--wait-pid`, `--replace`, `--target`,
  `--sha256` (the expected hash of the staged file) parsing, the wait loop with a 30 s ceiling, a
  re-hash of the staged file immediately before the copy (a mismatch refuses and keeps the old
  launcher, launcher.md §7.4), the copy, the restart, the error file, and the exit codes.
- Restart arguments are an allowlist decided by the spawning launcher — none, or one already
  validated `sixm://` URL — never inherited arbitrary command-line text (launcher.md §7.4).
- `apps/launcher/src/main.rs`: dispatch to the helper before any window is created or any logging guard
  is opened on a replaced path.
- `apps/launcher/src/wiring.rs`: the "self-update available" path that stages the artifact, spawns the
  helper and exits cleanly (Home shows the outcome after the restart).
- The wait must also handle a pid that is already gone (the user closed the window) and a target that
  is still locked by another process.

## Out of scope

- Choosing the artifact and verifying its signature and hash (M5-005, M5-012).
- Linux packaging and re-exec ([launcher.md §12](../launcher.md#12-linux-m10), M10, open question 10).
- Updating the client DLL (M5-003) or the CEF bundle (M5-012).
- Any automatic background update check.

## Acceptance criteria

- `cargo test -p sixm-launcher` includes `update_apply::tests::two_binaries_replace_each_other`:
  integration with two throwaway copies of a test binary in a temp dir shows the helper replaces the
  target and starts it with the received arguments (work order row 12).
- `cargo test -p sixm-launcher` includes `update_apply::tests::wait_pid_timeout_writes_last_error`:
  a live pid that never exits makes the helper give up at the 30 s ceiling, write `last-error.txt`
  with the pid and keep the staged file.
- `cargo test -p sixm-launcher` includes `update_apply::tests::missing_staged_file_starts_the_old_launcher`
  and `update_apply::tests::already_gone_pid_copies_immediately`.
- `cargo test -p sixm-launcher` includes `update_apply::tests::staged_file_hash_mismatch_refuses_the_copy`:
  a staged file swapped after download fails the helper's re-hash, the old launcher restarts, and
  `last-error.txt` names the mismatch.
- Manual check, recorded in the M5 exit note: a locally staged newer build replaces the running
  launcher, the restarted window shows the new version, and the staged file is deleted afterwards.
- `cargo run -p sixm-launcher -- --apply-update` with no arguments exits non-zero with one message and
  touches nothing.

## Notes / references

- Spikes that can change this issue: none. The Windows image-locking rule is operating-system
  behaviour, not a layer property; M1-012's Proton answers affect M10's updater, not this one.
- The 30 s wait and the staged-file naming are initial values tuned here
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- [launcher.md §7](../launcher.md#7-versions-update-manifest-channels-self-update) also lists
  `[launcher].min_version`: if the launcher is older than the manifest demands, this helper is the only
  path forward, which is why it must work before any client install is offered.
- No plan document says whether the helper deletes `last-error.txt` on a later success; keep it and let
  the next successful update overwrite it (open question, low cost).
