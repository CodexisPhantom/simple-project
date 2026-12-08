# Launcher on Linux: detect and start larp Proton

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-launcher, area/sixm-layers, type/feature, status/provisional, platform/linux
- Size: M
- Depends on: M1-012, M5-002, M5-003
- Budget: none

## Context

D13 makes the launcher native on both platforms, and the client DLL stays a Windows target that on
Linux runs inside larp's Proton release ([ADR-0013](../decisions/0013-platforms.md), R6,
[answers-A](../../bootstrap/answers-A.md) Q6). [launcher.md](../launcher.md) §12 is the design and
names four unknowns: which script to invoke and with which arguments, the prefix the user's release
uses, whether `LOCALAPPDATA` and `SIXM_LAUNCH` reach the Windows process, and whether CEF works.
Spike 12 answers them; this issue consumes the answers, and until it does "the Linux build detects
the release folder, shows the Proton path, and refuses to install rather than guessing a prefix".

The design already contains the hook this issue needs: the profile resolver takes an `Environment`
value instead of calling `std::env`, "so the Linux build substitutes the prefix's `drive_c` paths
without a second code path" (launcher.md §12). This is work order row 21.

## Scope

- `crates/adapters/layers/src/platform/linux.rs`: the prefix path mapping, grown from the stub the
  module tree describes as "prefix path mapping, XDG handler; starts empty".
- `crates/adapters/layers/src/locate.rs`: resolve an `Environment` built from the release's prefix
  into `ModsFolders`, install folder and data folders, with the Windows and Linux separators both
  covered.
- `crates/adapters/layers/src/detect.rs`: fingerprint the Proton release folder (the release's
  `linux/` scripts and `README-LINUX.txt`, `third_party/larp/docs/releases.md`
  as cited in launcher.md §12) and keep the ambiguity rule.
- `crates/adapters/layers/src/process.rs`: the layer-running gate for a Wine-hosted `larp.exe`.
- `crates/adapters/layers/src/handoff.rs`: which handoff mechanism survives the release's wrapper,
  per spike 12 — `SIXM_LAUNCH` if the environment passes through, the fixed-path launch file
  otherwise (launcher.md §9.2).
- `crates/adapters/layers/src/status.rs`: read the status file at the mapped host path.
- `data/layers/larp.toml` (and a fork's file when spike 12 covers it): the Proton start fields the
  spike's argv answer requires. Profile data only, per [ADR-0026](../decisions/0026-layer-data.md).
- `apps/launcher/src/wiring.rs`: build the Linux `Environment` and pass it in; the Slint screens
  stay thin bindings (launcher.md §11).

## Out of scope

- CEF under Proton: that is M10-007, and ui.md §9 lets the Linux client ship without in-game UI.
- A second Linux code path in `install.rs`: the install logic stays shared, only the paths differ.
- VIctory on Linux, the `sixm://` handler (M10-006), launcher packaging and self-update (M10-008).
- Removing the "refuse rather than guess" guard for anything spike 12 did not answer.

## Acceptance criteria

- Unit, `cargo test -p sixm-layers --features install`: `prefix_path_mapping` maps a fixture
  `C:\users\u\AppData\Local\larp\mods` to `<prefix>/drive_c/users/u/AppData/Local/larp/mods`, and
  the resolver takes the prefix from the injected `Environment`, asserted by construction (no
  `std::env` call in the resolver).
- Unit: `proton_release_detection` returns `Identified(Larp)` with the Proton start spec on a
  fixture release tree, and refuses with the resolved path shown and no install attempted on a
  Windows-only larp folder, matching launcher.md §12.
- Manual on Linux, quoted in the pull request with the launcher log and the status file: detect the
  release, install `sixm-client.dll` inside the prefix's mods folder, start through the release's
  own script, and watch `phase` move `loading → image_found → game_api_ready → in_game`
  ([observability.md](../observability.md) §4).
- The handoff is proven for the case spike 12 reports: with `SIXM_LAUNCH` set the environment
  reaches the Windows process and the launch file is consumed; with it unset the fixed-path file is
  consumed inside the 120 s freshness window (launcher.md §9.2, launcher.md §13). The result is
  written into §12.
- The status file is read across the prefix boundary: the window shows `dll_version`, `game_build`
  and `loader_state` from a file the DLL wrote inside the prefix. If `%LOCALAPPDATA%` does not
  resolve as expected, the fallback in [observability.md](../observability.md) P7 is the one
  implemented — log root from an environment variable the launcher sets — and both §2.3 there and
  launcher.md §12 are updated in the same pull request.
- A stale copy in any of the three mods folders inside the prefix is found and reported with the
  folder order (M5-004's scan, re-run on the mapped paths).
- Launcher startup and memory re-measured on Linux: window interactive ≤ 1 s and RSS ≤ 80 MB, both
  initial values from launcher.md §13, recorded in that table with a platform column.
- No benchmark: "the launcher has no per-frame work", so its two measurable numbers are the two
  above (launcher.md §5, closing note).

## Notes / references

- Spikes that can change this issue: M1-012 (script, argv, prefix path, environment pass-through);
  M1-011 only if a fork ships its own Proton release.
- The launcher's open questions 5 and 6 (launcher.md) are the ones spike 12 closes; question 10 is
  M10-008.
- Open question: spike 12 may answer only part of the four unknowns. If so, split this issue: the
  detect-and-show half ships first with the install guard intact, and the install-inside-the-prefix
  half follows. Do not ship a guessed prefix.
- Open question: whether `process.rs` can find a Wine-hosted process by name at all on Linux. The
  Windows probe is `Toolhelp`; the plan names no Linux mechanism, so this is discovered while
  implementing and reported to launcher.md §12.
- Related: [launcher.md](../launcher.md) §12 and §5 work order row 21; M5-002 and M5-003 for the
  detection and install it reuses.
