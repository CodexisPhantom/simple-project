# ADR-0022: Game image discovery and build identity

## Status
Accepted (pending M1 spike 2 in-game confirmation of the headers-hash amendment below); refines
[ADR-0012](0012-game-builds.md)

## Context
Layers map the game under different module names (`third_party/vicehook/src/core.cpp:105-133`);
larp patches title code (`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), so a hash of
the mapped `.text` is unstable. Answers Q13.

## Decision
- Select the game module by its CodeView `RSDS` record whose PDB name ends with
  `game_scarlett_master.pdb` (case-insensitive). The 64 MiB size is a sanity check; module-name
  prefixes are optional hints in the host profile. Offline, the larp prepare code names the patched
  copy `larp-image-<16 hex>.dll` (`third_party/vodka/crates/larp-loader/src/prepare.rs:28-31`) and
  the packaged 1.0.2.1 BLAKE3 hash starts with `b99f876b74d4a77f`
  (`third_party/vodka/crates/larp-game/src/lib.rs:39`), so `larp-image-` is a hint; whether larp,
  larp-amd and ReVictory all map that name and whether the CodeView suffix matches on every layer
  are pending in-game verification (unverified spike 2 claim).
- Build id = PE `TimeDateStamp` + SHA-256 of the PE headers (with the layer/loader-owned fields in
  the amendment zeroed) + CodeView GUID and age. This is the "hash of the image" of D12.
- No match in `data/builds/` means the client refuses to start and logs the identity it found.

## Amendment (headers-hash normalization; pending M1 spike 2 in-game verification)
The normalization design is justified offline by the larp prepare source. larp and its forks
prepare a DLL copy (`third_party/vodka/crates/larp-loader/src/prepare.rs:34-44`) and patch
`FileHeader.Characteristics` (lines 52-57), `OptionalHeader.AddressOfEntryPoint` (line 58),
`OptionalHeader.CheckSum` (line 59), `OptionalHeader.DllCharacteristics` (lines 60-65), the import
data directory (lines 70-81) and the bound-import data directory (lines 82-84) before
`LoadLibraryExW`; Windows then writes the relocated `OptionalHeader.ImageBase` into the mapped
header, which also varies with ASLR. The in-game measurements claimed by spike 2 — raw on-disk
header SHA-256 `1e3ae857…`, raw mapped hash `9171064f…` (base-dependent), first `BuildId` from the
raw mapped header refused as an unknown build, normalized
`7e4cf638cd8febe355ca959252b3f8eda48db1f7a30b4b98a60f9d2eb0e03f31` and `BuildId`
`1794606036-7e4cf638cd8febe3` on larp, larp-amd and ReVictory — have no committed evidence and are
pending in-game verification (provisional reference values only).

The hash is therefore still over `e_lfanew .. OptionalHeader.SizeOfHeaders` plus the CodeView GUID
and age, but the SHA-256 zeroes those seven fields before hashing. The rest of the block,
including the section table, stays covered. The design is covered by
`identity::tests::headers_hash_ignores_loader_and_prepare_patches` and
`identity::tests::headers_hash_covers_the_section_table`; offline reproduction of the on-disk
normalized hash is the job of `cargo xtask build-id` (M2-016).

## Consequences
- The same build is designed to have the same id on every layer; the in-game check on larp,
  larp-amd and ReVictory is pending in-game verification (the spike 2 report claims identical
  `1794606036-7e4cf638cd8febe3`, with no committed evidence).
- A layer that patches a header field outside the masked set produces a different id and is
  refused, never "close enough"; selection still succeeds by CodeView, and the difference is a
  finding to amend this ADR again rather than to work around in code.
- A fork that renames the image changes `image_name_hints` only.

## Alternatives rejected
- Timestamp only (ViceHook, Kerosene): collides across rebuilds.
- Timestamp + `SizeOfImage` (Kerosene): weak.
- Hash of mapped sections: changed by layer patches and relocations.
- Raw mapped header hash: changed by larp's prepare patches (`prepare.rs:52-84`) and Windows
  writing the relocated `ImageBase`; in-game falsification is pending verification (see
  Amendment).
