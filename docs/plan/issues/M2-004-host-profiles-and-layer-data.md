# Host profiles (larp, larp-amd, ReVictory) and layer data

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, area/sixm-layers, type/feature, platform/windows
- Size: M
- Depends on: M1-001, M0-002
- Budget: none

## Context

[ADR-0026](../decisions/0026-layer-data.md) splits layer knowledge in two: `sixm-layers` owns *where
a layer keeps its files* (`data/layers/<layer>.toml`), `sixm-host` owns *how the layer loads and runs
us* ([launcher.md §2](../launcher.md#2-where-layer-knowledge-lives)). The launcher needs the same
files and cannot link a Windows-only in-game crate, so the data is shared. Today neither
`crates/adapters/layers/` nor `data/layers/` exists, and `sixm-host/src/profile.rs` is a stub.

The per-layer facts and their sources are the table in
[game-adapter.md §4](../game-adapter.md#4-host-profiles); "only what differs between layers" is the
rule, so present-target quirks and module-name hints stay here while folder strings come from the
parsed data.

## Scope

- `crates/adapters/layers/src/lib.rs`, `error.rs`, `layer.rs`: `LayerId`, `LayerProfile`,
  `LayerCapabilities` (the schema-plus-identity part only).
- `crates/adapters/layers/src/profile.rs`: embedded `data/layers/*.toml` plus the
  `%LOCALAPPDATA%\SixM\layers\` override, unknown fields rejected.
- `data/layers/larp.toml`, `larp-amd.toml`, `revictory.toml`, `victory.toml`.
- `crates/adapters/host/src/profile.rs`: `HostProfile` as typed views over the parsed data plus the
  code-only fields (`image_name_hints`, `present: PresentTarget`, `dll_name`), and `detect` mapping a
  module list to a profile.
- `crates/adapters/layers/Cargo.toml`: `install` feature defaulting off, so the DLL links only
  parsing and identity.

## Out of scope

- `locate.rs`, `detect.rs`, `install.rs`, `shadow.rs`, `manifest.rs`, `update.rs`, `process.rs`,
  `handoff.rs`, `status.rs`, `report.rs` in `sixm-layers`: launcher work, M5 (launcher work-order
  rows 1-17).
- The VIctory loader contract: unknown until M1-011; the profile file ships with
  `host_dlls_supported = false` and the M10 issue M10-004 revisits it.
- Running the present hook: only the *target* per profile is described here.

## Acceptance criteria

- `cargo test -p sixm-layers` includes `parses_every_shipped_profile`, `unknown_field_is_rejected`,
  `override_directory_wins`, and `release_profile_matches_larp_amd_folder_order` (the three folders
  and their order against [game-adapter.md §4](../game-adapter.md#4-host-profiles)).
- `cargo test -p sixm-host` includes `detect_picks_the_profile_for_each_mvp_layer` over synthetic
  module lists and `unknown_layer_yields_none`.
- `cargo build -p sixm-layers --target x86_64-unknown-linux-gnu` succeeds: the crate carries no
  `#![cfg(windows)]` ([ADR-0026](../decisions/0026-layer-data.md)).
- `cargo xtask layering` passes with `sixm-layers` under `crates/adapters/` and `sixm-host` depending
  on it; `sixm-host` still holds no folder string (grep for `larp` in `crates/adapters/host/src` finds
  only comments and profile names).
- In game, one client run per MVP layer logs `host_profile = <layer>` and the status file carries the
  same value; recorded as an M2 entry in [game-adapter.md §6](../game-adapter.md#6-tests).

## Notes / references

- Overlap to keep clean: [launcher.md](../launcher.md#5-work-order) row 1 is tagged M5 and reads
  "`sixm-layers` skeleton, `data/layers/*.toml` schema, embedded plus override loading", which is this
  issue's work, and row 2 (`locate.rs`) is M5-010, which depends on this one. Proposed doc fix: row 1
  is re-tagged "M2 (schema, profile, embedded+override), M5 (folder resolution, step 2)".
- [launcher.md §3](../launcher.md#3-the-layers-we-support) carries the fingerprint evidence;
  scoring and ambiguity rules are `detect.rs` and stay in M5. This issue only needs the folders.
- Decision refs: [ADR-0026](../decisions/0026-layer-data.md), [ADR-0011](../decisions/0011-delivery-launcher.md),
  D2, D11, layering rules 3 and 4.
