# `sixm-ui-helper` subprocess and CEF install layout

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M0-001, M7-001
- Budget: none

## Context

Work order row 6 of [ui.md](../ui.md#5-work-order), with #476. CEF cannot run from the mods folder: the
layer loads every `.dll` it finds there (`third_party/larp/apps/larp/src/mods.rs:391`, cited in
[third_party.md](../research/third-party.md)), and Chromium's sandbox cannot be set up from inside the
game. So the browser is a program of its own, `sixm-ui-helper`, in the CEF folder
([ui.md](../ui.md#8-lifecycle-process-model-and-install-layout), R7 in [risks.md](../risks.md)). This
issue creates the install check, the channel to the helper and the helper itself, and nothing else: it
proves the process model before any paint exists.

## Scope

- `install.rs`: the §8 layout, `version.txt` checked before anything is started, and on any failed check
  an atomic `cef-status.toml` write (temporary file + rename, §8 handshake) recording `state`,
  `expected`, `found` and, for a hash failure, `bad_file`. This issue owns the layout and both file
  contracts; it does not download anything.
- `wire.rs`, `client.rs`: the frames and the client's end of the channel, plain Rust, with a fuzz target.
- `launch.rs`: the start on Windows as [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout)
  says (handle list, environment block, job).
- `helper/`, `apps/ui-helper`: `sixm-ui-helper.dll`, loaded by CEF's `bootstrap.exe`; CEF by full path;
  `CefSettings` as [ui.md](../ui.md#3-off-screen-rendering) lists.
- `data/cef.toml`: the pinned CEF bundle with its hash, for CI and the launcher.
- `cargo xtask cef-bundle`: the zip that the launcher installs, out of that bundle and our library; it
  refuses one signed file of the two.

## Out of scope

- Downloading, verifying or repairing CEF: the **launcher** owns all of it (D11). The launcher
  downloads the bundle against the signed update manifest (per-file sizes and digest are the trust
  anchor; `version.txt` is only the install receipt), stages it, renames it into
  `cef\<cef-version>\`, and writes `version.txt` last — the `Step::Cef` half of M5-012. The client read of
  `cef-status.toml` is the trigger; there is no in-game download and no polling.
- The request handler, the browser, the iframe and the paint path: M7-004, M7-012, M7-003.
- Proton: M1-012 and M10.

## Acceptance criteria

- `version.txt` missing, a version mismatch, a missing helper and a file whose sha256 does not match all
  yield a refused install with the log line naming the file, and no helper is started.
- The same four cases each write `cef-status.toml` (§8) with the right `state`, `expected` and `found`,
  by rename; a successful check writes no status file.
- A test on the Windows runner starts the real helper and proves from the running processes that the
  renderer is in the sandbox.
- There is no way to start the helper without the sandbox.
- A helper that is killed, hangs or sends nonsense leaves the client running, with the events
  [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout) names.
- `log_severity` follows the client's log level from M0-001.

## Notes / references

- Open until the game shows it: whether a layer lets the client start a program (then the launcher
  starts it), the cost of a frame and the memory (B4).
- Resolved here (was an open question): the repair handshake is the `cef-status.toml` file of
  [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout), written by this issue's
  `install.rs` check, read by the launcher at startup, acted on by the launcher's `Step::Cef`
  download-and-install. No IPC, no polling, no client download. The launcher side is decided in
  [launcher.md §8](../launcher.md#8-cef-bundle): it reads `cef-status.toml` at startup and before
  Play, gates Play while a repair is pending (reason named, repair offered, one explicit warned
  override); this issue only guarantees the file.
- Cite D10 for the "no separate window, no device created here" constraint ([ADR-0010](../decisions/0010-in-game-ui.md)).
