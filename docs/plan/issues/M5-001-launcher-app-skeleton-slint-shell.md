# Launcher app skeleton and Slint shell

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional
- Size: M
- Depends on: none
- Budget: none

## Context

The launcher is the only thing a player installs ([ADR-0011](../decisions/0011-delivery-launcher.md),
[launcher.md](../launcher.md#1-constraints-the-design-obeys)). This issue creates the app crate and
the window: argument dispatch, the screen router, Home, Progress and the error dialog, all driven by
fixture data so later issues can fill in policy without touching the shell
([launcher.md](../launcher.md#11-ui-screens-slint), work order row 14).

Screens hold no decisions; every rule worth a test lives in `sixm-layers`
([00-context.md §5.3](../../bootstrap/00-context.md) rule 6,
[launcher.md](../launcher.md#11-ui-screens-slint)). Slint compiles out of tree through `build.rs`
(`slint_build`), so no UI file is loaded at runtime.

## Scope

- `apps/launcher/Cargo.toml`: package `sixm-launcher`, `sixm-layers`, `sixm-common` (logging, paths)
  and `sixm-proto` as dependencies, `slint` and `slint-build` in `[workspace.dependencies]`
  (convention 7), plus the `sixm-layers/install` feature for the launcher side only.
- `apps/launcher/build.rs`: `slint_build::compile("ui/app.slint")` into `OUT_DIR`.
- `apps/launcher/src/main.rs`: crate doc with *Owns* / *Must not* / *Depends on* / *Entry points*;
  dispatch for normal start, `--apply-update` (stub that reports "not implemented" until M5-013) and
  a `sixm://` URL argument (parser from M5-006), `--version` printing the launcher version.
- `apps/launcher/src/error.rs`: one `Error` enum, `anyhow` at the boundary only.
- `apps/launcher/src/screens.rs`: the screen enum and transitions, no policy.
- `apps/launcher/src/screens/home.rs`, `apps/launcher/src/screens/progress.rs`: thin bindings.
- `apps/launcher/src/wiring.rs`: creates the Slint window and the callbacks; the real
  `UpdateSource` and `ProcessProbe` are constructed here (stubs until M5-012/M5-015).
- `apps/launcher/ui/app.slint`: window, router, shared types; `apps/launcher/ui/home.slint`,
  `apps/launcher/ui/progress.slint`.
- Logging through `sixm-common` with `Role` for the launcher; one log file under
  `sixm-telemetry::paths`, the same layout every other binary uses.

## Out of scope

- The setup, settings, connect and diagnostics screens (M5-009).
- Layer detection, install, manifest, handoff, status, report: this issue renders fixture data.
- The `sixm://` registry handler and single-instance forwarding (M5-016); only the argument shape.
- Self-update (M5-013).

## Acceptance criteria

- `cargo run -p sixm-launcher` opens an interactive window in 1 s or less, measured by hand with a
  stopwatch from process start to the first responsive frame; RSS stays at or below 80 MB in Task
  Manager with the window idle ([launcher.md](../launcher.md#13-numbers-in-this-document)).
- `cargo run -p sixm-launcher -- --version` prints the version from `Cargo.toml` and exits 0.
- `cargo test -p sixm-launcher` includes `screens::tests::router_reaches_every_screen`: each screen
  id of [launcher.md §11](../launcher.md#11-ui-screens-slint) has a route and a fixture state.
- Manual check, recorded: Home, Progress and the error dialog render from a handwritten fixture
  status object; the error dialog shows one failure, one cause, one next step.
- `cargo xtask layering` passes: the app depends on `sixm-layers` and core crates, never the reverse.
- `cargo clippy --workspace --all-targets -- -D warnings` stays green.

## Notes / references

- Spikes that can change this issue: none. The shell renders whatever the status file holds, so no
  M1 result changes it.
- Resolved in session C: the 1 s window and the 80 MB RSS targets live in
  [performance.md](../performance.md)'s launcher table, outside D15, measured in launcher.md work order
  step 14; [launcher.md §13](../launcher.md#13-numbers-in-this-document) points to it. `Budget:` stays
  `none` because no frame, tick or network budget applies to the launcher.
- The UI file list in [launcher.md](../launcher.md#1-crates-and-modules) has no error dialog file:
  the dialog is currently expected to live in `app.slint`. If it grows its own screen file, that is a
  new path the plan does not name — open question.
- Slint licence and version pinning are not decided in any plan document; the workspace dependency
  line is the place that decision lands (open question, owner dev-a).
- Existing state: `apps/launcher/` does not exist yet; the workspace `members = ["apps/*", ...]` glob
  picks the crate up as soon as the directory exists.
