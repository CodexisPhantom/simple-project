# ADR-0026: Layer layout facts as data in `sixm-layers`

## Status
Accepted; amends layering rule 3 of `00-context.md` §5.4

## Context
Rule 3 says only `sixm-host` knows how a layer loads DLLs and where its folders are. The launcher
must know the same folders and executables (install, stale-copy scan, start) and cannot link
`sixm-host`, a Windows-only in-game crate ([launcher.md](../launcher.md), answers-A Q15).

## Decision
Layer filesystem facts (mods folders and their order, executables, data folders, env switches)
live in `data/layers/<layer>.toml`, read by the adapter crate `sixm-layers` at
`crates/adapters/layers/`. `sixm-host` and `sixm-launcher` both depend on it. The loading contract
(when DLLs load, loader lock, module naming, present path quirks) stays in `sixm-host`'s host
profiles. Rule 3 reads: "Only `sixm-layers` knows where a layer keeps its files; only `sixm-host`
knows how a layer loads and runs us."

## Consequences
- A new layer is a data file plus, if its loading contract differs, a host profile.
- `sixm-layers` is cross-platform (the Linux launcher reads it), so it has no `#![cfg(windows)]`.

## Alternatives rejected
- Duplicate the folder list in the launcher: two sources drift (gotcha 3 of the digest is exactly this failure).
- Launcher depends on `sixm-host`: drags a Windows-only in-game crate into a desktop app.
