# Log daily rotation, retention sweep, size safety net

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/sixm-common, type/feature
- Size: S
- Depends on: M0-001
- Budget: none

## Context

Logs live per user under `%LOCALAPPDATA%\SixM\logs\<role>\`, never in a layer's folders, and one
runaway `trace` filter must not fill a disk
([observability.md §2.3](../observability.md#23-files-rotation-retention)). Three mechanisms with three
different jobs:

- daily rotation, one file per process with the pid in the prefix so two servers or two bots on one
  machine never interleave;
- a retention sweep at startup and on demand: delete files older than `retention_days` (7), then, if the
  directory still exceeds `max_dir_mb` (200), the oldest first; the same sweep deletes a
  `sessions/<id>` directory whose newest file is older than 30 days (initial, tune in M3), never
  the current session (§2.3, §2.6 — recordings hold other players' data, so they do not live
  forever by default);
- a size safety net: a file that reaches `max_file_mb` (64) is split into `.2`, `.3` by the same writer.

The arithmetic behind the defaults is in §2.3: ~0.3 MB/h at info level, ~7 MB a day, ~50 MB a week, so
200 MB is a fourfold margin. The split is dead code in practice and exists only as a guard.

## Scope

- `crates/core/common/src/logging/rotation.rs`: daily naming via the appender's `Rotation::DAILY`, the
  `<role>-<pid>.<YYYY-MM-DD>.log` file name, the retention sweep (age, then total size, oldest first)
  with a dry-run mode for tests, and the `RollingWriter` wrapper that splits at `max_file_mb`.
- `crates/core/common/src/logging.rs`: run the sweep once at `init` and expose it for the on-demand
  call the launcher will make (M5).
- `crates/core/common/src/config.rs` is not touched here: the values come from `LogSettings`, whose
  fields M0-001 already declares.

## Out of scope

- The launcher's "export logs" flow and its size cap (M5).
- Compressing rotated files, a syslog or journald sink, remote log shipping.
- The metrics line and its interval (M0-008) and the crash record (M0-010).
- Retention counts for dumps beyond the 5-newest cap of §3.3: M1 owns the dump cap; this sweep
  owns only the 30-day session-directory rule above.

## Acceptance criteria

- `cargo test -p sixm-common` includes `logging::rotation::tests::file_name_has_role_pid_and_date`,
  asserting the exact name shape of §2.3 for two roles and two pids in one directory.
- `cargo test -p sixm-common` includes `logging::rotation::tests::sweep_deletes_by_age_then_by_size_oldest_first`:
  a temp directory with fabricated modification times loses the expired files first, and the size pass
  then removes the oldest survivors until the total fits `max_dir_mb`.
- `cargo test -p sixm-common` includes `logging::rotation::tests::sweep_never_deletes_the_current_file`,
  so a running process keeps its own file even when the directory is over the cap.
- `cargo test -p sixm-common` includes `logging::rotation::tests::sweep_deletes_stale_sessions_only`:
  a session directory whose newest file is older than 30 days is removed, a newer one and the
  current session are kept.
- `cargo test -p sixm-common` includes `logging::rotation::tests::file_at_max_file_mb_is_split_into_second_part`,
  writing past a small `max_file_mb` and asserting the `.2` file exists and the first stops at the cap.
- Manual check: with a 30-day-old file dropped into `logs/server/`, `cargo run -p sixm-server` removes it
  and logs one line counting the sweep.
- `cargo clippy --workspace --all-targets -- -D warnings` stays green.

## Notes / references

- `tracing-appender`'s `RollingFileAppender` covers daily rotation and a count-based `max_log_files`,
  but neither age-based retention nor a byte cap per file, which is why the sweep and the split are
  ours. Keep the split to the ~40 lines §2.3 promises; if it grows past that, re-read the requirement.
- Startup-only sweeping keeps the game thread free of file I/O; the on-demand path is what the launcher
  calls before building a report bundle.
- Failures here are non-fatal: a sweep that cannot delete a locked file logs one warning and counts it,
  never fails `init` (the flow-5 rule of §P4).
- Existing state: no rotation code exists; `crates/core/common` has no dependencies today, so this issue
  inherits everything M0-001 added.
