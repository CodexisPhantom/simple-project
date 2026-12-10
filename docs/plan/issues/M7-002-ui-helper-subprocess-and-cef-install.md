# `sixm-ui-helper` subprocess and CEF install layout

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M0-001, M7-001
- Budget: none

## Context

Work order row 6 of [ui.md](../ui.md#5-work-order). CEF cannot run from the mods folder: the layer loads
every `.dll` it finds there (`third_party/larp/apps/larp/src/mods.rs:391`, cited in
[third_party.md](../research/third-party.md)), so `libcef.dll` lives under `%LOCALAPPDATA%\SixM\cef\<cef-version>\`
and is loaded by full path, with the renderer/GPU processes launched from `sixm-ui-helper.exe`
([ui.md](../ui.md#8-lifecycle-process-model-and-install-layout), R7 in [risks.md](../risks.md)). This
issue creates the install check, the library loader, the CEF app wiring and the helper binary, and
nothing else: it proves the process model before any paint exists.

The pinned CEF version and the exact `cef-rs` surface are M1 spike 8's result
([ui.md](../ui.md#7-spike-dependencies)).

## Scope

- `crates/adapters/ui-cef/src/lib.rs`, `error.rs`: crate doc block, `Error`/`Result`.
- `crates/adapters/ui-cef/src/config.rs`: `CefConfig` for the settings that are not `UiConfig` (install
  root, cache path, log severity, `no_sandbox`), documented defaults.
- `crates/adapters/ui-cef/src/install.rs`: `CefInstall` over the §8 layout, `version.txt` checked before
  loading anything, and on any failed check an atomic `cef-status.toml` write (temporary file +
  rename, §8 handshake) recording `state`, `expected`, `found` and, for a hash failure, `bad_file`.
  `LoadLibraryExW` with `LOAD_WITH_ALTERED_SEARCH_PATH` and a full path. This issue owns the layout
  and both file contracts; it does not download anything.
- `crates/adapters/ui-cef/src/library.rs`: the `cef-rs` library handle plus process-wide
  initialize/shutdown ordering; `CefInitialize` once, `CefShutdown` once from SixM's own UI thread, never
  from `DllMain`.
- `crates/adapters/ui-cef/src/app.rs`: `CefApp`, the `app` custom-scheme registration point, request
  context creation hook and browser-process wiring (the handler bodies land in later issues).
- `crates/adapters/ui-cef/src/helper.rs`: `run_helper_process()`, the helper's only entry.
- `apps/ui-helper/src/main.rs`: `#![cfg(windows)]`, `ExitCode` from `sixm_ui_cef::run_helper_process()`,
  no logic (rule 6 of [../architecture.md](../architecture.md#conventions-inside-every-crate)).
- `CefSettings`: `browser_subprocess_path`, `windowless_rendering_enabled`, `shared_texture_enabled`
  and `multi_threaded_message_loop` set as [ui.md](../ui.md#3-off-screen-rendering) lists.

## Out of scope

- Downloading, verifying or repairing CEF: the **launcher** owns all of it (D11). The launcher
  downloads the bundle against the signed update manifest (per-file sizes and digest are the trust
  anchor; `version.txt` is only the install receipt), stages it, renames it into
  `cef\<cef-version>\`, and writes `version.txt` last — the `Step::Cef` half of M5-012, whose text
  is corrected by request to the launcher agent (this issue does not state that M7 downloads CEF,
  and M5-012 must not state that M7 fills the step in). The client read of `cef-status.toml` is
  the trigger; there is no in-game download and no polling.
- The request handler, the browser, the iframe and the paint path: M7-004, M7-012, M7-003.
- `no_sandbox` on Linux/Proton: M1-012 and M10.
- Any recovery from a crashed helper beyond the log line M7-007 owns.

## Acceptance criteria

- `cargo build -p sixm-ui-helper --target x86_64-pc-windows-msvc` succeeds and
  `cargo build --workspace --target x86_64-pc-windows-msvc` stays green, so the helper does not break the
  CI workspace build.
- Unit tests colocated in `install.rs` per crate convention 10: `version.txt` missing, `version.txt`
  version mismatch, `sixm-ui-helper.exe` missing, and a file whose sha256 does not match all yield a
  refused install with the log line naming the file, and the client stays Dormant.
- The same four cases each write `cef-status.toml` (§8) with the right `state` (`missing`,
  `mismatch`, `corrupt` + `bad_file` for the hash case), `expected` and `found`, by rename (no
  temporary file left behind, a concurrent reader never sees a torn file); a successful check
  writes no status file.
- A test asserts the resolved library path is absolute and starts with the install root: the loader is
  never given a bare `libcef.dll`.
- Launching the built helper with the subprocess arguments `sixm-ui-cef` passes it initializes and exits
  with code 0; the transcript goes in the pull request.
- `CefShutdown` is reached at most once per process: a test that runs stop and start twice against a mock
  library asserts exactly one shutdown call, and the code path from `DllMain` only signals the worker
  (spike 1's rule, [game-adapter.md](../game-adapter.md#3-entering-the-process)).
- `log_severity` follows the client's log level from M0-001: a test maps each level and asserts the CEF
  value.

## Notes / references

- Spikes that can change this issue: M1-008 (which CEF/`cef-rs` version exposes `OnAcceleratedPaint`,
  `SetWindowlessFrameRate`, the subprocess path and the full-path loader; it also decides the install
  layout and the memory split), M1-012 (whether the helper and Chromium's sandbox start under Proton).
- Open question: [ui.md](../ui.md#6-tests) asks for "process starts and exits cleanly" with no test file
  named. The crate's module tree lists only `tests/request.rs` and `tests/origin.rs`, so this issue uses
  unit tests in `install.rs` plus the recorded manual launch.
- Resolved here (was an open question): the repair handshake is the `cef-status.toml` file of
  [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout), written by this issue's
  `install.rs` check, read by the launcher at startup, acted on by the launcher's `Step::Cef`
  download-and-install. No IPC, no polling, no client download. The launcher side is decided in
  [launcher.md §8](../launcher.md#8-cef-bundle): it reads `cef-status.toml` at startup and before
  Play, gates Play while a repair is pending (reason named, repair offered, one explicit warned
  override); this issue only guarantees the file.
- Cite D10 for the "no separate window, no device created here" constraint ([ADR-0010](../decisions/0010-in-game-ui.md)).
