# DLL status file write and phases

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: M
- Depends on: M0-007, M1-001, M2-003
- Budget: none

## Context

Q15 in [answers-A.md](../../bootstrap/answers-A.md): the launcher must know which DLL the game
actually loaded and how far it got.
[observability.md §4](../observability.md#4-the-client-status-file-q15) fixes the file
(`status\sixm-client.json`, atomic replace), the `phase` sequence
`loading → image_found → game_api_ready → in_game → shutting_down`, and the `loader_state` values
where `inert_second_instance` and `unsupported_build` are the two refusals this milestone creates. The
write side is M2, the read side is M5-007.

The file is also where the M2 exit criterion "unknown build refused with a log line" becomes
observable to a human and to the launcher: `unsupported_build` plus `unknown build
<timestamp>/<hash16>` is exactly what the launcher will report later.

## Scope

- `crates/adapters/host/src/status.rs`: `ClientStatus`, the phase transitions, the atomic write
  (`…json.tmp` then `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`), the JSON field set of
  [observability.md §4](../observability.md#4-the-client-status-file-q15).
- `crates/adapters/host/src/attach.rs`: write `loading` first, then each phase as the worker reaches it,
  and the refusal states.
- `crates/adapters/host/src/config.rs`: the status directory from `sixm-telemetry::paths`.

## Out of scope

- Reading and watching the file from the launcher, the stale-copy dialog and the version matrix: M5-007
  and M5-004.
- The crash record: M0-010 and M2-015.
- The launch handoff file (`SIXM_LAUNCH`): the launcher writes it, M5-006.

## Acceptance criteria

- `cargo test -p sixm-host` includes `status_round_trips_every_documented_key` (the JSON has exactly
  the keys of [observability.md §4](../observability.md#4-the-client-status-file-q15), no more, no
  fewer), `atomic_replace_leaves_no_tmp_file` (a fault injected between write and rename), and
  `phase_order_is_monotonic` (a regression from `in_game` to `image_found` is refused).
- `cargo test -p sixm-host` includes `second_instance_writes_inert_second_instance` and
  `unknown_build_writes_unsupported_build_with_the_computed_id` (the payload carries
  `unknown build <timestamp>/<hash16>`).
- In game, a normal run writes every phase in order and ends at `in_game`, with `dll_path`,
  `dll_version`, `commit`, `host_profile`, `game_build` and `protocol_version` filled; the launcher is
  not needed to check it (the file is read back by hand in the M2 exit run).
- In game, a run with a tampered or missing build file writes `unsupported_build`, installs no detour
  and calls no native: the log shows one error line and the frame counter of the game is untouched
  (checked by the absence of `tick` log lines).
- The write happens off the game thread (worker and refusal paths only); a grep of `status.rs` for
  `install`/`call` shows no native path.

## Notes / references

- Work-order row 8 of [observability.md P5](../observability.md#p5-work-order) reads "M1 (write),
  M5 (read)"; the frozen table places the write in M2 because the phases only become meaningful once
  discovery, build data and the tick exist. Proposed doc fix: row 8's milestone cell becomes
  "M2 (write), M5 (read)".
- The launcher deletes the file before starting the game, so the file it finds afterwards belongs to
  the process it started. Nothing here should try to be cleverer than that.
- Decision refs: Q15, [observability.md §4](../observability.md#4-the-client-status-file-q15),
  [ADR-0011](../decisions/0011-delivery-launcher.md), D12.
