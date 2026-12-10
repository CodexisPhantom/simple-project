# Layer setup, Settings, Connect and Diagnostics screens

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional
- Size: M
- Depends on: M5-001, M5-002, M5-004, M5-006, M5-007, M5-008, M5-011
- Budget: none

## Context

The remaining five screens of [launcher.md §11](../launcher.md#11-ui-screens-slint) turn the crate
types into something a player can use: Layer setup (candidate roots, fingerprint result, the ambiguity
question, install folder and writability), Settings (channel, resolved install folder, CEF version,
re-check on start, report contents), Connect (address field, `sixm://` handling, recent servers),
Progress (step, bytes, current file, cancel) and Diagnostics (status contents, mods folder listing with
shadow markers, log tail, dump list, copy paths, export).

All of it stays thin: a screen binds fields and raises callbacks, and the decision it appears to make
was already made in `sixm-layers` (work order row 15, [00-context.md §5.3](../../bootstrap/00-context.md)
rule 6). Journaling and side effects belong in `wiring.rs`.

## Scope

- `apps/launcher/ui/setup.slint`, `apps/launcher/ui/settings.slint`, `apps/launcher/ui/connect.slint`,
  `apps/launcher/ui/progress.slint`, `apps/launcher/ui/diagnostics.slint` plus their router entries in
  `apps/launcher/ui/app.slint`.
- `apps/launcher/src/screens/setup.rs`, `settings.rs`, `connect.rs`, `progress.rs`, `diagnostics.rs`:
  bindings and callbacks only.
- `apps/launcher/src/wiring.rs`: the callbacks that call `sixm-layers` (detect, install, channel
  switch, address parse, status watch, report preview) and marshal results into screen state.
- The confirmations the plan requires: channel switch is explicit, ambiguous layer choice is explicit,
  shadow removal is explicit, a `sixm://` target waits for the user's Connect press with the host
  and port shown (launcher.md §9.3), and the report shows contents and size before writing a byte.
- Progress states for download and install, with cancel that leaves the installed DLL untouched.

## Out of scope

- Home and the error dialog (M5-001) and the version matrix that sits on Home (M5-017).
- The server browser screen, its rows and filters (`apps/launcher/src/screens/browser.rs`, M8).
- Login and account screens (M8).
- Any new rule in the crate layer: if a screen seems to need one, it belongs in `sixm-layers` under
  its own issue.

## Acceptance criteria

- Manual check, recorded in the M5 exit note: an ambiguous fixture tree (two matching profiles) shows
  the question, the answer is stored, and the dialog does not appear again on the next start.
- Manual check: a channel switch asks for confirmation and the Home channel label follows; a
  `beta`-only manifest requested as `stable` is displayed as refused rather than silently switched.
- Manual check: the address field accepts `host`, `host:port`, `[v6]:port`, and a malformed address
  keeps the window open with one cause and one next step; no process is spawned.
- Manual check: Diagnostics lists the mods folders in loader order with the winning copy marked, shows
  the status file fields and the log tail, and the export button opens the preview with contents and
  size before writing.
- `cargo test -p sixm-launcher` includes `screens::tests::every_screen_has_a_reachable_route` and
  `screens::tests::progress_cancel_returns_to_home` (state transitions only).
- Review check, recorded: no `sixm_layers::install` or `sixm_layers::detect` call appears in
  `apps/launcher/src/screens/`; all of them are in `wiring.rs`.

## Notes / references

- Spikes that can change this issue: M1-011. If VIctory turns out to have a mods folder, the
  "detected, unsupported" panel gains a real next step, and if ReVictory needs its own launcher window
  driven, the setup and start flow gains a guided step ([launcher.md open questions 3 and 4](../launcher.md#open-questions)).
- The Connect screen holds no port default: it displays the value from `sixm_proto::DEFAULT_PORT` and
  never a literal ([launcher.md §9.3](../launcher.md#93-direct-connect)).
- Recent servers come from the config's `[connect] last` and `[favorites]` entries (M5-011).
- The CEF row in Settings shows the installed bundle version from the launcher's own check
  (launcher.md §8); reinstall/repair and remove actions call M5-012's path. "Installing CEF is
  M7's" was an earlier draft and is withdrawn — M7-002 owns the layout contract only.
- Slint has no error-dialog file in the plan's UI list; the error surface is `app.slint` today
  (see M5-001).
