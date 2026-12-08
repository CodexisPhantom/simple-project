# Process probe, running-layer gate and launcher single instance

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: S
- Depends on: M5-010
- Budget: none

## Context

The image section of a loaded DLL cannot be replaced, so installing while the game runs fails with
`ERROR_SHARING_VIOLATION` (32), `ERROR_ACCESS_DENIED` (5) or `ERROR_USER_MAPPED_FILE` (1224). Rather
than surfacing that, the launcher checks first and blocks the install with "close <exe> first" plus the
process id ([launcher.md §5](../launcher.md#5-installing-the-client-dll), work order row 6). It never
terminates the layer process.

Two launchers installing at once repeat the `.part`/`.old` dance twice — Kerosene's duplicated-plugin
lesson (`third_party/Kerosene/src/instance.cpp:10-14`, digest gotcha 17) — so the launcher holds
`Local\sixm-launcher` for its lifetime and a second instance either forwards its `sixm://` URL or shows
the existing window.

## Scope

- `crates/adapters/layers/src/process.rs` (feature `install`): the `ProcessProbe` trait,
  `running(exe_name, root) -> Option<u32>`.
- `crates/adapters/layers/src/platform/windows.rs`: a Toolhelp32 snapshot probe matching the
  executable name and the layer root.
- The gate: install and update refuse while the probed process lives, with the pid; a 1 s poll (initial,
  tuned here) flips the Home button to enabled after the user closes the game.
- `Local\sixm-launcher` single instance: second start detects the held name and reports it in a form
  the forwarding path in M5-016 consumes.
- Unit tests with a fake probe; the real probe is exercised by hand.

## Out of scope

- Replacing a file that is locked anyway (the retry ladder in M5-003); this issue prevents the common
  case, it does not replace the fallback.
- Forwarding the URL over a pipe or raising the existing window (M5-016).
- Terminating any process, including the one this launcher spawned (M5-014 handles a stuck start on the
  user's request).
- A cross-platform process probe for Linux; `platform/linux.rs` starts empty and M10 fills it.

## Acceptance criteria

- `cargo test -p sixm-layers --features install` includes `process::tests::running_process_blocks_the_install`
  with a fake probe returning a pid, and `process::tests::absent_process_allows_the_install`.
- `cargo test -p sixm-layers --features install` includes
  `process::tests::gate_names_the_executable_and_the_pid` so the message the UI shows is testable.
- Manual check, recorded in the M5 exit note: with `larp.exe` running, install is blocked with the pid;
  closing the game flips the button within one poll (about 1 s) and the install then succeeds.
- Manual check: a second launcher instance does not open a second window and the first one stays
  responsive.
- `cargo test -p sixm-layers` without the feature builds; the DLL side links no probe.

## Notes / references

- Spikes that can change this issue: none directly. M1-001 confirms the loader behaves as the digest
  says, which is why the block is a prevention and not a guess.
- `Local\` (session-scoped) is correct: two users on one machine have separate sessions and separate
  install folders.
- The 1 s poll is initial and tuned here ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- Windows' Toolhelp API is the only probe the plan names; whether it misses a process started with a
  different executable name per fork is M1-011's business (ReVictory ships
  `ReVictory-RDNA3.exe`, which the profile's `process_names` field already covers).
