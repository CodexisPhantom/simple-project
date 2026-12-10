# ADR-0002: Supported runtime layers and install path

## Status
Accepted

## Context
PC players run the Xbox build through community layers. larp has a documented `mods\` loader
(`third_party/larp/apps/larp/src/mods.rs`, header doc); the forks and VIctory are unverified.
Source: `docs/bootstrap/00-context.md` D2, section 2.

## Decision
Support larp and its forks first, VIctory second. For larp, install the client DLL into
`%LOCALAPPDATA%\larp\mods` (per user, outside the layer's install). Install paths for the other
layers come from M1 spike 11.

## Consequences
- `sixm-host` has one profile per layer (layering rule 3 as amended by [ADR-0026](0026-layer-data.md)).
- The launcher detects layers and knows their mods folders ([launcher.md](../launcher.md)).

## Alternatives rejected
- Install into `<larp-root>\mods`: touches the layer's install, breaks on layer updates.
- Ship our own layer: out of scope for two developers; duplicates larp.
