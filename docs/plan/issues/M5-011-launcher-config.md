# Launcher config: load, save, migrate, fingerprint revalidation

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional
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

## Scope

- `apps/launcher/src/config.rs`: the launcher's sections (`channel`, `[layer]`, `[install]`, `[cef]`,
  `[connect]`, `[favorites]`, `[updates]`, `[report]`), load, save through `sixm-common` paths,
  schema field and migration, and preservation of foreign sections and unknown keys.
- Revalidation: recompute the stored fingerprint through M5-002's digest, and on a mismatch surface
  "layer changed" state with both records instead of overwriting silently.
- `apps/launcher/src/screens.rs` state that drives which record is shown (state only).
- Unit tests next to `config.rs` with a temp directory.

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
- `cargo test -p sixm-launcher` includes `config::tests::schema_bump_migrates`: a `schema = 0` file
  loads, gains `schema = 1`, and keeps the user's channel and last server.
- `cargo test -p sixm-launcher` includes `config::tests::changed_fingerprint_triggers_redetect`: a
  stored fingerprint that no longer matches the root puts the launcher in the "layer changed" state
  and keeps the previous install record readable.
- `cargo test -p sixm-launcher` includes `config::tests::chosen_layer_is_reused_while_the_fingerprint_matches`,
  proving the ambiguity dialog does not reappear.
- `cargo test -p sixm-launcher` includes `config::tests::unwritable_config_dir_reports_and_continues`:
  the launcher starts read-only rather than failing to open.
- Review check: the launcher writes no key it does not own; the section list above matches
  [launcher.md §3](../launcher.md#3-data).

## Notes / references

- Spikes that can change this issue: M1-011. `layer.exe`, the fingerprint hash inputs and
  `layer.chosen` semantics all follow from the evidence spike 11 confirms.
- Tension to settle with the plan: [00-context.md §5.3](../../bootstrap/00-context.md) rule 6 says apps
  hold no logic, while [launcher.md §1](../launcher.md#1-crates-and-modules) puts config load and save
  in `apps/launcher/src/config.rs` and work order row 4 asks for tests. The narrow reading: keep it in
  the app, test it there, and move it into `sixm-layers` only if a second consumer appears. Open
  question for the owner (see report).
- Whether the config file is per-user or per-machine is fixed by the path: `%LOCALAPPDATA%`, per user,
  the same rule as the mods folder (D2).
- Windows uses DPAPI and Linux a `0600` file for secrets ([security.md](../security.md#open-questions)
  open question 5); nothing in this issue is secret, so neither applies yet.
