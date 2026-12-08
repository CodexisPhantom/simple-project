# Start the layer and watch for the DLL to load

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M1-011, M5-006, M5-010, M5-015
- Budget: none

## Context

Play must start the layer's own executable, in its own root, with the profile's arguments and nothing
else ([launcher.md §9.1](../launcher.md#91-what-the-launcher-starts), work order row 11). cwd is a
profile field because victory-bogdy reads `victory.toml` relative to the working directory
(`runtime/crates/victory-core/src/config.rs:62-77`), and the initial argv guess is
`["run", "--execute"]` for larp and larp-amd because larp-amd runs its mods loader only for
`run --execute` (`third_party/larp-amd/apps/larp/src/main.rs:216-220`). The exact argv per release is
unverified until M1-011.

The launcher never sets `LARP_*` variables and never unsets one: a set `LARP_NO_MODS` is a diagnostic
("the layer will not load SixM"), shown with its value and the fix, because a set variable silently
disables the loader when its trimmed value is `1` (`mods.rs:368`).

After the spawn the interesting failures are visible only through the status file and the process: a
layer that exits before writing one, a phase that stops moving while the process lives, and a stale
DLL — each has its own explanation in
[launcher.md §9.4](../launcher.md#94-start-to-connected).

## Scope

- `crates/adapters/layers/src/process.rs`: argument and cwd assembly from the profile's `[start]`
  section, the `SIXM_LAUNCH` value, and the delete-status-file-before-spawn step. No module in the
  plan's tree owns this; see Notes.
- `apps/launcher/src/wiring.rs`: the spawn itself and the exit watch, since starting a process is the
  app's job.
- The "SixM did not load" explanation: the three mods folder paths, the value of `LARP_NO_MODS`, and
  the layer's `play.log` tail when present.
- The phase renderer's patience rule: a phase that stops moving with a live process stays on that
  phase and offers export, with no invented timeout.
- A second `sixm://` arrival while a game runs offers to restart, never two silent game processes.
- Measure and log the interval from Play to the first `server_state = connecting`, as
  [security.md](../security.md#open-questions) open questions 3 and 4 require, and record it in the M5
  exit note.

## Out of scope

- The `ProcessProbe` and the running-layer gate (M5-015); this issue consumes them.
- Writing `pending.json` and its freshness rules (M5-006).
- The status comparison policy and its outcome table (M5-007); this issue renders the outcome the
  status file produces.
- Killing a process: only a process this launcher spawned may be terminated, and only on the user's
  request.
- Proton start scripts and prefix paths ([launcher.md §12](../launcher.md#12-linux-m10), M10).

## Acceptance criteria

- `cargo test -p sixm-layers` includes `start::tests::argv_and_cwd_per_profile`: larp, larp-amd and
  ReVictory each assemble their declared `args` and `cwd`, and `victory.toml`'s empty args produce no
  arguments at all.
- `cargo test -p sixm-layers` includes `start::tests::environment_carries_only_the_launch_path`: the
  inherited environment plus `SIXM_LAUNCH`, with no `LARP_*` value written and `LARP_NO_MODS`
  untouched.
- `cargo test -p sixm-layers` includes `start::tests::status_file_is_deleted_before_the_spawn`, so the
  file read afterwards is necessarily from the process we started.
- Manual check, recorded in the M5 exit note: larp, larp-amd and ReVictory each start from Play and the
  DLL loads; a normal manual `larp.exe` start still works with no launcher involved.
- Manual check: `LARP_NO_MODS=1` in the user's environment produces the diagnostic with the value and
  the fix, and Play stays available (the variable is not ours to unset).
- Manual check: a layer that exits before writing a status file shows "SixM did not load" with the
  three folder paths and the `play.log` tail.
- The Play-to-connecting interval is logged once per start with a millisecond value and copied into the
  M5 exit note (feeds [security.md](../security.md#open-questions) open questions 3 and 4).

## Notes / references

- Spikes that can change this issue: M1-011 (the exact argv that makes each release run its mods
  loader, and whether ReVictory's own launcher window must be driven —
  [launcher.md open questions 1 and 3](../launcher.md#open-questions)) and M1-006 (if a launcher relay
  becomes necessary, the value passed in `SIXM_LAUNCH` is the relay address instead of the server).
- If a release only runs through its own launcher window, the profile gets empty args and the launcher
  guides the user through that window once, then waits for the process — a flow change, not a code
  change beyond argument assembly.
- A cold start maps the game image and compiles pipelines, so "phase has not moved" is never a timeout;
  the honest answer is the export button.
- No module in [launcher.md §1](../launcher.md#1-crates-and-modules) owns spawning: `process.rs` is the
  probe and the gate, and the tree has no `start.rs`. This issue puts argument assembly in
  `crates/adapters/layers/src/process.rs` unless the owner prefers a new `start.rs` — open question,
  since inventing a module path is exactly what the plan does not do.
- The spawn itself has no measurable budget; the only user-facing latency target is the 1 s window
  (M5-001).
