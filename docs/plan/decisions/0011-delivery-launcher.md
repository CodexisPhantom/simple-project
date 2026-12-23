# ADR-0011: Launcher in Slint over an existing layer

## Status
Accepted

## Context
SixM code must run in the game process, which a layer starts. Source:
`docs/bootstrap/00-context.md` D11, D2.

## Decision
Users install the SixM Launcher. It detects the installed layer, installs the SixM client DLL into
that layer's mods folder, checks versions and starts the game. UI in Slint (native, low memory,
royalty-free option, [ADR-0040](0040-noncommercial-license.md), no webview).

## Consequences
- See [launcher.md](../launcher.md). The launcher never redistributes a layer or game files (R5).
- First install is a per-user portable executable (no machine-wide installer, no elevation);
  updates after that come only through the signed manifest chain
  ([ADR-0027](0027-release-signing.md), launcher.md §14). Windows builds are Authenticode-signed
  ([ADR-0036](0036-windows-code-signing.md)).
- Linux packaging format is decided by M10-008 amending this ADR.

## Alternatives rejected
- Tauri/Electron: webview memory cost, against D15's spirit.
- Manual DLL install only: error-prone, no version checks.
