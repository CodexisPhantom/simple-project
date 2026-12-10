# Launcher config: struct and load/save in the app; migration and revalidation in `sixm-layers`

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, area/sixm-layers, type/feature, status/provisional
- Size: S
- Depends on: M5-002, M5-010
- Budget: none

## Context

One config file, `%LOCALAPPDATA%\SixM\config.toml`, shared with the client: the launcher rewrites only
the keys it owns and preserves every other section and unknown key, because the client's `[ui]`
settings live in the same file (TOML per D16, user-editable)
([launcher.md §3](../launcher.md#3-data), open question 13, work order row 4).

The file also carries the detection result: `layer.id`, `layer.root`, `layer.exe`, the fingerprint
hash, `layer.chosen` once the user resolved an ambiguity, and the resolved folders. On every start the
fingerprint is recomputed; a mismatch (the layer was updated or switched) re-runs detection and keeps
the old install record visible until the new one is confirmed.

Rule 6 splits the work, and the split is the point of this issue: the app holds the serde struct and
calls `sixm-common`'s config loader, while every decision about the stored file lives in
`sixm-layers` — migration in `crates/adapters/layers/src/config.rs`, revalidation in
`crates/adapters/layers/src/detect.rs` ([launcher.md §1](../launcher.md#1-crates-and-modules)).

## Scope

- `apps/launcher/src/config.rs`: the launcher's sections (`channel`, `[layer]`, `[install]`, `[cef]`,
  `[connect]`, `[favorites]`, `[updates]`, `[report]`) as one serde struct, and load and save through
  `sixm-common`'s config loader. No policy. `[updates]` carries `last_sequence` per channel (the
  anti-rollback floor, launcher.md §7.1) and the last accepted manifest hash; migration from a
  config without them starts the floor at 0 for that channel and records it on the next accepted
  manifest.
- `crates/adapters/layers/src/config.rs`: the `schema` field and the migration from `schema = 0` to
  `schema = 1`, preserving the user's channel and last server.
- `crates/adapters/layers/src/detect.rs`: revalidation — recompute the stored fingerprint through
  M5-002's digest and return a "layer changed" value carrying both records instead of overwriting
  silently.
- Preservation of foreign sections and unknown keys, so the client's `[ui]` section survives a save.
- `apps/launcher/src/screens.rs` state that drives which record is shown (state only).
- Unit tests next to the two `sixm-layers` modules with a temp directory, and next to the app's
  struct.

## Out of scope

- The detection itself (M5-002); this issue calls it.
- The Settings screen widgets (M5-009).
- The client's `[ui]` section contents (M7).
- Secure storage of anything secret: no token, no key. When M8 adds a launcher account, its token
  storage is a separate decision ([security.md](../security.md#open-questions) open question 5).
- File locking between two launchers: single instance is M5-015.

## Acceptance criteria

- `cargo test -p sixm-launcher` includes `config::tests::roundtrip_preserves_foreign_sections`: a file
  with a `[ui]` section and an unknown key survives a load and save byte-for-byte outside the keys the
  launcher owns.
- `cargo test -p sixm-launcher` includes `config::tests::unwritable_config_dir_reports_and_continues`:
  the launcher starts read-only rather than failing to open.
- `cargo test -p sixm-layers` includes `config::tests::schema_bump_migrates`: a `schema = 0` file loads,
  gains `schema = 1`, and keeps the user's channel and last server.
- `cargo test -p sixm-layers` includes `detect::tests::changed_fingerprint_triggers_redetect`: a stored
  fingerprint that no longer matches the root returns the "layer changed" value with the previous
  install record readable.
- `cargo test -p sixm-layers` includes
  `detect::tests::chosen_layer_is_reused_while_the_fingerprint_matches`, proving the ambiguity dialog
  does not reappear.
- Review check: the launcher writes no key it does not own; the section list above matches
  [launcher.md §3](../launcher.md#3-data), and the app holds no migration or revalidation code.

## Notes / references

- Spikes that can change this issue: M1-011. `layer.exe`, the fingerprint hash inputs and
  `layer.chosen` semantics all follow from the evidence spike 11 confirms.
- Resolved in session C: rule 6 of [00-context.md §5.3](../../bootstrap/00-context.md) holds —
  `apps/launcher/src/config.rs` keeps only the serde struct and load/save through `sixm-common`'s
  config loader, while the schema migration moves to `crates/adapters/layers/src/config.rs` and the
  fingerprint revalidation to `crates/adapters/layers/src/detect.rs`.
- Whether the config file is per-user or per-machine is fixed by the path: `%LOCALAPPDATA%`, per user,
  the same rule as the mods folder (D2).
- Windows uses DPAPI; Linux refresh-token storage (Secret Service, `0600` fallback, decision
  rules) is M10-009. Nothing in this issue is secret, so neither applies yet.
