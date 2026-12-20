# ADR-0022: Game image discovery and build identity

## Status
Accepted (confirmed by M1 spike 2, 2026-12-20, with the headers-hash amendment below); refines
[ADR-0012](0012-game-builds.md)

## Context
Layers map the game under different module names (`third_party/vicehook/src/core.cpp:105-133`);
larp patches title code (`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), so a hash of
the mapped `.text` is unstable. Answers Q13.

## Decision
- Select the game module by its CodeView `RSDS` record whose PDB name ends with
  `game_scarlett_master.pdb` (case-insensitive). The 64 MiB size is a sanity check; module-name
  prefixes are optional hints in the host profile. Spike 2 confirmed this on larp, larp-amd and
  ReVictory: all three map the title as `larp-image-b99f876b74d4a77f.dll`, the CodeView suffix
  matched on every layer, and `larp-image-` was added to the hints as a fallback only.
- Build id = PE `TimeDateStamp` + SHA-256 of the PE headers (with the layer/loader-owned fields in
  the amendment zeroed) + CodeView GUID and age. This is the "hash of the image" of D12.
- No match in `data/builds/` means the client refuses to start and logs the identity it found.

## Amendment (M1 spike 2, 2026-12-20): layer and loader patch the mapped headers
Spike 2 found the mapped header block is not byte-identical to the file on disk. larp and its forks
prepare a DLL copy (`third_party/vodka/crates/larp-loader/src/prepare.rs`) and patch
`FileHeader.Characteristics`, `OptionalHeader.AddressOfEntryPoint`, `OptionalHeader.CheckSum`,
`OptionalHeader.DllCharacteristics`, the import data directory and the bound-import data directory
before `LoadLibraryExW`; Windows then writes the relocated `OptionalHeader.ImageBase` into the
mapped header, which also varies with ASLR. On 1.0.2.1 the raw on-disk header SHA-256 was
`1e3ae857…`, the raw mapped hash was `9171064f…` (base-dependent), and the first `BuildId` computed
from the raw mapped header was refused as an unknown build.

The hash is therefore still over `e_lfanew .. OptionalHeader.SizeOfHeaders` plus the CodeView GUID
and age, but the SHA-256 zeroes those seven fields before hashing. The rest of the block,
including the section table, stays covered. With the normalization the mapped hash equals the
on-disk file's hash on every layer and across ASLR: `7e4cf638cd8febe355ca959252b3f8eda48db1f7a30b4b98a60f9d2eb0e03f31`
for 1.0.2.1, `BuildId` `1794606036-7e4cf638cd8febe3`, identical on larp, larp-amd and ReVictory,
and reproducible offline by `cargo xtask build-id` (M2-016). Covered by
`identity::tests::headers_hash_ignores_loader_and_prepare_patches` and
`build_id_hash_covers_the_section_table`.

## Consequences
- The same build has the same id on every layer; checked in game on larp, larp-amd and ReVictory
  on 2026-12-20 (identical `1794606036-7e4cf638cd8febe3`).
- A layer that patches a header field outside the masked set produces a different id and is
  refused, never "close enough"; selection still succeeds by CodeView, and the difference is a
  finding to amend this ADR again rather than to work around in code.
- A fork that renames the image changes `image_name_hints` only.

## Alternatives rejected
- Timestamp only (ViceHook, Kerosene): collides across rebuilds.
- Timestamp + `SizeOfImage` (Kerosene): weak.
- Hash of mapped sections: changed by layer patches and relocations.
- Raw mapped header hash: changed by larp's prepare patches and Windows writing the relocated
  `ImageBase` (falsified by M1 spike 2; see Amendment).
