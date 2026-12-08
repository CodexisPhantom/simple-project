# Hot reload in developer mode

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: S
- Depends on: M6-004
- Budget: none

## Context

A developer edits a resource file and the resource restarts, without a server restart and without the dev
server going dark on a typo: a 200 ms debounce, a failed reload that keeps the previous instance running,
a manifest change re-validated before the restart, and one reload per resource per 500 ms
([scripting.md](../scripting.md#73-hot-reload),
[scripting.md](../scripting.md#43-hot-reload)). It is D18 item 3 ([ADR-0018](../decisions/0018-scripting-experience.md))
and the M6 exit criterion's "hot reload works". This is work-order step 19.

## Scope

- `crates/core/scripting/src/host.rs` / `crates/core/resources/src/lifecycle.rs`: the reload entry point
  that stops and starts the same resource id, dropping the state bags it set, so a stale schema cannot
  survive a reload.
- The watcher over started packages, in `sixm-resources` (the module the plan names is not fixed; see
  Notes): file events, the 200 ms debounce window, the 500 ms per-resource rate limit, the previous
  package kept one version deep for the fallback.
- The manifest reload rule: a changed `resource.toml` is parsed first and restarts only if it validates.
- The console lines: `phone reloaded in 41 ms`, and `reload of phone failed, previous version is running`.
- Developer-mode gating: only with `sv_dev_mode 1` or an unlicensed server
  ([ADR-0009](../decisions/0009-server-licensing.md)); no watcher otherwise.

## Out of scope

- Watching the server's own configuration; a `server.cfg` change needs a restart and says so.
- The `sixm dev` CLI command that starts the developer-mode server: M6-015.
- Reloading a resource on the client from a server-side edit: client resources are reloaded by the server
  telling them to restart, which is the same lifecycle call and M10-free (no separate issue in v1).
- Watching during a non-developer session, where nothing may reload.

## Acceptance criteria

- `cargo test -p sixm-scripting --test hot_reload` asserts a good edit reloads within 50 ms for a
  three-script resource, a save that writes three files triggers exactly one restart (debounce), and two
  edits 100 ms apart produce one reload and a third after 500 ms.
- The fallback: an edit introducing a syntax error leaves the previous version running and logs the
  error; a second test edits `resource.toml` into an invalid file and asserts the running instance is
  untouched and no restart happened.
- State bags set by the resource are gone after a reload: asserted by reading `GlobalState` from the
  reloaded script.
- In-game check, recorded in the M6 exit report: edit, observe the reload line, and show a frame-time
  histogram of the reload compared with the no-reload baseline — no stutter.
- Developer mode off: the watcher is not started, asserted by a test that touches a file in a
  non-developer host and observes no reload.

## Notes / references

- Spikes that can change this issue: none. M1-010 only changes what a reload costs.
- Budget: none — the reload path is a developer path, but the 50 ms figure is asserted because a reload
  that blocks the tick would show up as a stutter in the in-game check.
- Path note: [scripting.md](../scripting.md#1-crates-and-modules) gives `sixm-resources` a
  `lifecycle.rs` but no watcher module, and no `notify`-style file-watching crate is named in the plan.
  The watcher therefore has no planned path — open question for the owner, including whether the file
  watching crate is a new workspace dependency.
- The debounce and rate-limit constants are configuration, not magic numbers in two places: they belong in
  `sixm-scripting::Config` (M6-005) or `sixm-resources::config`; the plan does not say which.
