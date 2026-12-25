# ADR-0002: Supported runtime layers and install path

## Status
Accepted; confirmed by M1 spike 11 (2026-12-19): larp, larp-amd and ReVictory all loaded
`sixm-client.dll` from `%LOCALAPPDATA%\larp\mods`, while the inspected VIctory release
(`victory 0.6.0` / ReVIctory v0.6.0) has no mods loader and stays unsupported. The V1.3/V1.4
`victory-amd.exe` build was not inspected (`to measure`).

Amended 2026-12-25 (#504): players have moved on, and the repositories of the four layers above are no longer
reachable. The layers to support now are Clancy 2.1.0, VIctory Bogdy (engine 3.1.1) and Kelvaroq 0.3.1. The launcher
lists them in that order, the older ones after them, whose profiles stay as measured. The new profiles come from the
layers' sources; nothing was run.

Amended 2026-12-25 (#510): on Linux the launcher also supports PengVIn 0.3.2, a Linux program that runs the game
itself. It takes a client of its own, installed as a package into its mods folder. Read in its sources; nothing was run.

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

For the current layers (#504):

- Clancy loads every DLL of its mods folders: install into `%LOCALAPPDATA%\clancy\mods`.
- VIctory Bogdy has no folder of the user. The launcher installs into `%LOCALAPPDATA%\SixM\mods\victory-bogdy` and
  names it in `BOGDY_MODS_DIR` for its own start, or installs into the folder the player has named there.
- Kelvaroq loads only the files that `KELVAROQ_MODS` names, from `%LOCALAPPDATA%\Kelvaroq\mods`. The launcher gives
  its start the player's list plus `sixm-client.dll`, and does not write the player's settings.
- All three are started by their program, past their own launcher or scripts. The folders with saves and caches, and
  the choices a start cannot do without, are taken from there; their other options are not applied.
- On Linux (#510), Clancy and VIctory Bogdy are started by their own scripts, which find Proton and the prefix and set
  up the variables; a Proton command of ours would be a second copy of that. The DLL goes into `mods` in the layer's
  folder, which needs no prefix and which both read, although it is inside the layer's install.

## Consequences
- `sixm-host` has one profile per layer (layering rule 3 as amended by [ADR-0026](0026-layer-data.md)).
- The launcher detects layers and knows their mods folders ([launcher.md](../launcher.md)).

## Alternatives rejected
- Install into `<larp-root>\mods`: touches the layer's install, breaks on layer updates.
- Ship our own layer: out of scope for two developers; duplicates larp.
- Start VIctory Bogdy through its own PowerShell script, or Kelvaroq through its launcher: the script needs
  PowerShell 7 found first, and Kelvaroq's launcher replaces the list of mods.
