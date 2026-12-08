# `sixm-layers` folder resolution and launcher-side layer fields

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional
- Size: S
- Depends on: M2-004
- Budget: none

## Context

Layer filesystem facts are data, not code in two places ([ADR-0026](../decisions/0026-layer-data.md)):
`data/layers/<layer>.toml` declares executables, mods folders in loader order, the install folder and
the fingerprint evidence, and the adapter crate `sixm-layers` resolves them against a real machine.
The launcher cannot link `sixm-host`, a Windows-only in-game crate, so the same crate serves both
([launcher.md](../launcher.md#2-where-layer-knowledge-lives), work order rows 1 and 2).

Two constraints shape the resolver. Everything that names a folder or environment variable is
injected as an `Environment` value, never read from `std::env` inside the crate, so the Linux build
substitutes a Proton prefix's `drive_c` paths without a second code path
([launcher.md](../launcher.md#12-linux-m10)). And the facts come from source, not from a run:
larp and its forks load three folders, first wins, and skip duplicates by lowercased name
([research/third-party.md](../research/third-party.md), `third_party/larp/apps/larp/src/mods.rs:370-382`).

`M2-004` owns the host profiles and is expected to introduce `sixm-layers` and `data/layers/` for the
DLL side ([architecture.md](../architecture.md) marks the crate M2/M5,
[game-adapter.md](../game-adapter.md#4-host-profiles)). This issue completes the launcher-facing
half.

## Scope

M2-004 creates `sixm-layers` (`lib.rs`, `error.rs`, `layer.rs`, `profile.rs`, embedded and override
loading) and the four `data/layers/*.toml` files with the host-side fields. This issue extends them:

- `crates/adapters/layers/src/locate.rs`: `Environment` (injected `local_appdata`, `program_files`,
  `sep`, `variables`), `ModsFolders`, `resolve_folders(profile, root, env)` producing the three
  folders in loader order plus the install folder.
- `crates/adapters/layers/src/lib.rs`: `mod locate` and its `pub use`, behind the `install` feature.
- `data/layers/*.toml`: add the launcher-only fields of [launcher.md](../launcher.md#3-data)
  (install folder, `[fingerprint]`, `[start]`, `[support]`); `victory.toml` carries
  `mods_loader = false`, `[start] args = []` and `[support] state = "unsupported"`.
- Synthetic layer trees built inside the unit tests of `locate.rs` in a temp dir; no test reads the
  machine's `%LOCALAPPDATA%` ([launcher.md](../launcher.md#6-tests)).

## Out of scope

- Detection and fingerprint scoring (M5-002); this issue only declares the evidence fields.
- The load-contract facts that stay in `sixm-host::profile` (module hints, present target, DLL name);
  `M2-004` owns them.
- Prefix mapping and XDG handling (M10); `platform/linux.rs` starts empty.

## Acceptance criteria

- `cargo test -p sixm-layers` includes `profile::tests::every_shipped_profile_parses` and
  `profile::tests::unknown_field_rejected` (work order row 1).
- `cargo test -p sixm-layers` includes `profile::tests::override_wins_over_embedded`: a profile file
  in a temp override directory replaces the embedded one and the result is byte-identical to the
  override.
- `cargo test -p sixm-layers` includes `locate::tests::three_folder_order_per_profile`: root, exe
  directory and `local_appdata/larp/mods` in that order for larp, larp-amd and ReVictory, with the
  install folder equal to the last one.
- `cargo test -p sixm-layers` includes `locate::tests::missing_local_appdata_is_an_error` and
  `locate::tests::windows_and_linux_separators`, both driven only through the injected `Environment`.
- `cargo test -p sixm-layers` (no features) and `cargo test -p sixm-layers --features install` both
  build, proving the feature gate keeps install code out of the DLL side.
- `cargo xtask layering` passes with the crate classified as an adapter.

## Notes / references

- Spikes that can change this issue: M1-011 (the `[fingerprint]` file evidence and every release's
  argv in `[start]` are unverified today) and M1-012 (whether `%LOCALAPPDATA%` resolves inside a
  Proton prefix, which changes what `Environment` is filled with on Linux).
- Split with `M2-004` (decided in session C): M2-004 owns the crate skeleton, `profile.rs` and
  the host-side fields of `data/layers/*.toml`; this issue owns `locate.rs` and the launcher-side
  fields. The profile parse tests below re-run against the extended files.
- The workspace tree in [00-context.md §5.1](../../bootstrap/00-context.md) does not list
  `crates/adapters/layers/`; [architecture.md](../architecture.md) does, and ADR-0026 mandates it, so
  the bootstrap tree needs the line added (see report).
- `[support] state`/`reason` and `frames_generation` names in the example file are illustrative; the
  shipped schema must reject anything the launcher and host cannot both consume.
- Existing state: `crates/adapters/` holds `gta6/` and `host/` only; `data/` holds `builds/` only.
