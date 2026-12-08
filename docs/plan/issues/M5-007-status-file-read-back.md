# DLL status file read-back and the mismatch policy

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M2-017, M5-003, M5-006
- Budget: none

## Context

The status file is how the DLL tells the launcher what happened, and the only channel that survives a
layer which never lets us open a socket
([observability.md §4](../observability.md#4-the-client-status-file-q15), work order row 8 read side).
The launcher deletes the file before it starts the game, then watches it: `phase` moves `loading` →
`image_found` → `game_api_ready` → `in_game` → `shutting_down`, `loader_state` is one of
`initialising`, `initialised`, `inert_second_instance`, `unsupported_build`, `image_not_found`.

The comparison is the point of the issue: `dll_path` against the file the launcher installed,
`dll_version`/`commit` against the package it installed, and the launcher hashes the installed file
itself rather than asking the DLL to hash itself, so no extra I/O happens in the game process. Three
outcomes follow from the table in §4 and drive the screens in
[launcher.md §9.4](../launcher.md#94-start-to-connected): proceed, shadowing copy, or loading failed
before initialisation.

This issue owns the comparison and the outcome policy. The file itself is written by the DLL.

## Scope

- `crates/adapters/layers/src/status.rs`: the launcher's `Status` view with `schema`, `phase`,
  `loader_state`, `pid`, `written_unix_ms`, `dll_path`, `dll_version`, `commit`, `host_profile`,
  `game_build`, `protocol_version`, `launch_nonce`, `server_address`, `server_state`, `last_error`.
- The comparison: installed artifact versus `dll_path`/`dll_version`, plus the outcome enum with the
  three §4 outcomes and the six §9.4 failure rows.
- Poll interval 250 ms (initial, tuned here) and the rule that no timeout is invented for a phase
  that stops moving while the process lives.
- Reading `server_state = refused` as a connection refusal with the server's reason, not as a
  `loader_state` — the launcher introduces no second state vocabulary.
- `crates/adapters/layers/tests/status.rs`: a fixture writer that produces a status file per scenario.

## Out of scope

- Writing the status file, its phases and the DLL's atomic replace (`M2-017`).
- The per-process mutex behind `inert_second_instance`; `sixm-host` owns it
  ([game-adapter.md](../game-adapter.md)).
- The stale-copy scan itself (M5-004); this issue consumes its verdict and the status file's path.
- Rendering the phases and the failure rows (M5-009) and the version matrix on Home (M5-017).
- Any hash computed inside the game process.

## Acceptance criteria

- `cargo test -p sixm-layers --test status` runs `matching_path_and_version_proceeds`.
- `cargo test -p sixm-layers --test status` runs `dll_path_in_another_mods_folder_is_a_shadowing_copy`:
  the outcome names both paths and blocks.
- `cargo test -p sixm-layers --test status` runs `missing_file_or_unknown_pid_means_loading_failed`.
- `cargo test -p sixm-layers --test status` runs `unsupported_build_shows_identity_and_no_retry` and
  `inert_second_instance_points_at_the_shadow_scan`.
- `cargo test -p sixm-layers --test status` runs `refused_carries_the_server_reason`: `last_error`
  with the protocol message reaches the outcome the UI renders.
- `cargo test -p sixm-layers --test status` runs `poll_is_quarter_second_and_writes_once`: the watcher
  reads a rewritten file once per change, and 100 fixture rewrites in 250 ms produce at most the
  documented number of callbacks.
- Manual check, recorded in the M5 exit note: a real start shows `loading` → `image_found` →
  `game_api_ready` → `in_game` for larp, and the export button appears when a phase stops moving.

## Notes / references

- Spikes that can change this issue: M1-002. The `game_build` block is only as good as the identity
  hash that spike produces, and the `unsupported_build` row shows that identity to the user (D12).
- The 250 ms poll is a quarter of D1's 2 s "join visible to others" budget, so launcher feedback never
  dominates that number ([launcher.md §13](../launcher.md#13-numbers-in-this-document), tuned here).
- The status schema and field names are [observability.md §4](../observability.md#4-the-client-status-file-q15)'s;
  the launcher adds nothing to the file. Fields §4 does not show but
  [launcher.md §3](../launcher.md#3-data) needs (`launch_nonce`, `server_address`, `server_state`,
  `last_error`) must be confirmed in M2-017 — open question if they are not.
- The `dll_version` mismatch row offers the update and marks the shown state stale; the update itself
  is M5-012.
- Existing state: no status file reader exists in any crate yet; `crates/adapters/host/src/status.rs`
  is the writer, created by M2-017.
