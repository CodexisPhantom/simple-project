# ADR-0002: Supported runtime layers and install path

## Status
Accepted; confirmed by M1 spike 11 (2026-12-19): larp, larp-amd and ReVictory all loaded
`sixm-client.dll` from `%LOCALAPPDATA%\larp\mods`, while the inspected VIctory release
(`victory 0.6.0` / ReVIctory v0.6.0) has no mods loader and stays unsupported. The V1.3/V1.4
`victory-amd.exe` build was not inspected (`to measure`).

## Context
PC players run the Xbox build through community layers. larp has a documented `mods\` loader
(`third_party/larp/apps/larp/src/mods.rs`, header doc); M1 spike 11 (2026-12-19) verified its forks'
loaders and inspected the released VIctory `victory.exe` (`victory 0.6.0` / ReVIctory v0.6.0, no
loader); the V1.3/V1.4 `victory-amd.exe` build was not inspected. Source:
`docs/bootstrap/00-context.md` D2, section 2.

## Decision
Support larp and its forks first, VIctory second. For larp, larp-amd and ReVictory, install the
client DLL into `%LOCALAPPDATA%\larp\mods` (per user, outside the layer's install); all three
loaded it there in the spike 11 runs. The inspected VIctory release has no mods loader, so it stays
detected but unsupported; the uninspected V1.3/V1.4 build is carried to M10-004 (R12 open) rather
than closing it.

## Consequences
- `sixm-host` has one profile per layer (layering rule 3 as amended by [ADR-0026](0026-layer-data.md)).
- The launcher detects layers and knows their mods folders ([launcher.md](../launcher.md)).

## Alternatives rejected
- Install into `<larp-root>\mods`: touches the layer's install, breaks on layer updates.
- Ship our own layer: out of scope for two developers; duplicates larp.
