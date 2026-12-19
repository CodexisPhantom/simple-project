# ADR-0002: Supported runtime layers and install path

## Status
Accepted; confirmed by M1 spike 11 (2026-12-19): larp, larp-amd and ReVictory all loaded
`sixm-client.dll` from `%LOCALAPPDATA%\larp\mods`, while the inspected VIctory release has no
mods loader and stays unsupported.

## Context
PC players run the Xbox build through community layers. larp has a documented `mods\` loader
(`third_party/larp/apps/larp/src/mods.rs`, header doc); M1 spike 11 (2026-12-19) verified its forks'
loaders and inspected the released VIctory build (no loader). Source:
`docs/bootstrap/00-context.md` D2, section 2.

## Decision
Support larp and its forks first, VIctory second. For larp, larp-amd and ReVictory, install the
client DLL into `%LOCALAPPDATA%\larp\mods` (per user, outside the layer's install); all three
loaded it there in the spike 11 runs. The inspected VIctory release has no mods loader, so VIctory
stays detected but unsupported (R12 closed; M10-004 records the verdict).

## Consequences
- `sixm-host` has one profile per layer (layering rule 3 as amended by [ADR-0026](0026-layer-data.md)).
- The launcher detects layers and knows their mods folders ([launcher.md](../launcher.md)).

## Alternatives rejected
- Install into `<larp-root>\mods`: touches the layer's install, breaks on layer updates.
- Ship our own layer: out of scope for two developers; duplicates larp.
