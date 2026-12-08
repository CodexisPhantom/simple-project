# Log and crash-dump export

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M0-001, M0-007, M2-017, M5-010
- Budget: none

## Context

One action produces one artifact so a support conversation has something to work with
([launcher.md §10](../launcher.md#10-log-and-crash-dump-export),
[observability.md §8](../observability.md#8-launcher-export), work order row 13 and observability row
20). Observability §8 owns the artifact: sources, selection, the size cap and its derivation, the drop
order, the privacy pass and `--no-dumps`. This issue owns the launcher's share: its own log, the
layer's `play.log` when the profile declares one, ReVictory's `logs\`, the used launch file, and the
machine summary (OS build, GPU and driver, layer id and version, launcher version, client DLL version
and hash, game build from the status file, resolved mods folders with any shadowing copy marked).

Privacy matters because the zip leaves the machine (D7): every text entry passes §8's privacy pass,
and the launcher reports the per-file redaction count instead of inventing its own rules. A minidump
contains process memory including the session token, which is why the dump checkbox defaults on only
after a crash and why the UI warns before writing.

## Scope

- `crates/adapters/layers/src/report.rs` (feature `install`): `ReportRequest`, `Caps`, `CAPS`,
  `assemble(request, out_dir)` producing `manifest.txt` plus the zip.
- Entry enumeration per the §8 table, honouring the drop order (recordings, then the older dump, then
  yesterday's logs) and recording every drop and truncation in `manifest.txt`.
- The §8 privacy pass over text entries with a per-file redaction count; `--no-dumps` excludes `.dmp`
  files and says so.
- Output location: next to the launcher binary, falling back to `%LOCALAPPDATA%\SixM\exports\` when
  that is not writable.
- `crates/adapters/layers/tests/report.rs` with a fixture tree covering present, missing and oversize
  entries.

## Out of scope

- Producing any of the sources: logs (M0-001), paths (M0-007), crash records and dumps
  (M0-010, `M2-015`), the status file (`M2-017`).
- Uploading the zip; v1 uploads nothing, and M8's report endpoint is a separate explicit action on the
  same file.
- The screen that previews the contents and the size (M5-009).
- Redacting binary entries: they cannot be scrubbed, and the UI states that instead.

## Acceptance criteria

- `cargo test -p sixm-layers --features install --test report` runs
  `missing_sources_are_listed_in_manifest_txt`: with only logs present, the absent crash records,
  recordings and status file each have a line.
- `cargo test -p sixm-layers --features install --test report` runs `drop_order_is_recordings_then_dump_then_yesterday`:
  a fixture over the cap drops in that order and names each drop.
- `cargo test -p sixm-layers --features install --test report` runs
  `privacy_pass_replaces_values_and_counts_per_file`: a fixture log with `token=`, `password=` and
  `license_key=` lines becomes `<redacted>` with a count of 3 for that file.
- `cargo test -p sixm-layers --features install --test report` runs
  `no_dumps_excludes_dmp_and_says_so`, and `caps_are_taken_from_constants` asserts `CAPS` equals the
  values of [observability.md §8](../observability.md#8-launcher-export).
- `cargo test -p sixm-layers --features install --test report` runs
  `capped_settings_file_is_redacted_field_by_field` for the config entry.
- Manual check, recorded in the M5 exit note: a zip built from a crashed session opens, contains the
  launcher log, the layer's `play.log`, the crash record and one dump, and the size matches what the
  UI showed before writing.
- `cargo test -p sixm-layers` without the feature still builds; the DLL side links no zip writer.

## Notes / references

- Spikes that can change this issue: M1-001 (it confirms the log and dump locations the export
  enumerates) and M1-008 only indirectly, through the CEF entry M7 adds later.
- Contradiction to settle: [launcher.md §10](../launcher.md#10-log-and-crash-dump-export) says §8 owns
  the artifact and quotes a 200 MB cap and the name `sixm-diagnostics-<unix>.zip`, while
  [observability.md §8](../observability.md#8-launcher-export) states a 100 MB cap and
  `exports\sixm-report-<UTC>.zip`. Observability owns the artifact, so this issue implements 100 MB
  and the `sixm-report-<UTC>.zip` name, and launcher.md's numbers are stale (see report).
- The privacy pass is one policy, not two: the launcher never redacts on its own terms
  ([launcher.md §10](../launcher.md#10-log-and-crash-dump-export)).
- A running game appends to its log rather than locking it, so a partial tail is expected; a locked
  file is retried once, then skipped and listed.
- No budget applies: the zip is a user action, not a frame-path cost.
