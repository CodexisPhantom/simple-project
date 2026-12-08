# ADR-0022: Game image discovery and build identity

## Status
Accepted (pending M1 spike 2); refines [ADR-0012](0012-game-builds.md)

## Context
Layers map the game under different module names (`third_party/vicehook/src/core.cpp:105-133`);
larp patches title code (`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), so a hash of
the mapped `.text` is unstable. Answers Q13.

## Decision
- Select the game module by its CodeView `RSDS` record whose PDB name ends with
  `game_scarlett_master.pdb` (case-insensitive). The 64 MiB size is a sanity check; module-name
  prefixes are optional hints in the host profile.
- Build id = PE `TimeDateStamp` + SHA-256 of the PE headers and the CodeView GUID and age. This is
  the "hash of the image" of D12.
- No match in `data/builds/` means the client refuses to start and logs the identity it found.

## Consequences
- The same build has the same id on every layer; spike 2 checks this on larp, larp-amd, ReVictory.

## Alternatives rejected
- Timestamp only (ViceHook, Kerosene): collides across rebuilds.
- Timestamp + `SizeOfImage` (Kerosene): weak.
- Hash of mapped sections: changed by layer patches and relocations.
