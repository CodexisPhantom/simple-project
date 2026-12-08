# Position log format, writer, reader and `compare`

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-telemetry, type/feature
- Size: M
- Depends on: M0-007, M3-001, M3-015
- Budget: B1 (<= 1 ms per frame)

## Context

The D1 exit test is not a feeling: it compares the owner's log with the observer's log and requires
every matched sample to be within 0.5 m on foot and 2 m in a vehicle
([observability.md §6.3](../observability.md#63-comparison-and-the-d1-thresholds),
[ADR-0001](../decisions/0001-mvp-scope.md)). That comparison needs a file format that is honest about
ticks, roles and sessions, cheap enough to write from the game thread inside B1, and readable as a
fixed stride so the tool stays trivial.

The format is fixed here and nowhere else: a 128-byte header and 32-byte records, little-endian, no
compression ([observability.md §6.2](../observability.md#62-file-format)). 32 bytes is what makes the
reader a fixed stride over a memory map and the writer one `write_all` of a stack array, and the
`EVENT` record is what makes "join or leave visible within 2 s" computable from the same two files
(`observer.join_visible(peer).tick - owner.own_spawn_done.tick <= 60`).

Only the format half lands in M3. The wiring — who writes the owner role and who writes the observer
role in a real client and in the bot — is observability work order row 12's M4 half, and the
`cargo xtask exit-test` CLI is M4.

## Scope

- `crates/core/telemetry/src/position_log.rs`: the public entry points — open for write, open for read,
  the record types.
- `crates/core/telemetry/src/position_log/format.rs`: byte layouts, magic `SIXMPLOG`, format version 1,
  the `SAMPLE`, `EVENT` and `CLOCK` records and their flag bits.
- `crates/core/telemetry/src/position_log/writer.rs`: ring plus writer thread, sample period, the
  header fields written from role, protocol version, tick rate, build id and session.
- `crates/core/telemetry/src/position_log/reader.rs`: fixed-stride reader with validation (magic,
  version, record kind, truncation).
- `crates/core/telemetry/src/position_log/compare.rs`: owner/observer pairing by session id, the D1
  error metrics (count, matched/gap, mean, p50, p95, p99, max, 20 worst samples), the per-kind split
  and the 2 s grace window after a spawn or an ownership change.
- `crates/core/telemetry/benches/position_log_write.rs`.
- `crates/core/telemetry/tests/position_log.rs`.

## Out of scope

- `cargo xtask exit-test` and its report formats (M4, work order row 13).
- Wiring owner and observer roles into `sixm-client-core` and `sixm-bot` (M4-009); M3-008 writes a
  single owner role to prove the writer has a caller.
- Crash records and the status file (M0-007, M0-010, M2-017).
- Any compression, indexing, or streaming aggregation of a log.

## Acceptance criteria

- Unit `crates/core/telemetry/tests/position_log.rs`: a byte round trip for all three record kinds;
  the header is exactly 128 bytes and a record exactly 32, asserted with `size_of` and a golden file
  committed in the test directory.
- The reader rejects a bad magic, an unknown format version, and a file one byte shorter than a record,
  naming the byte offset in each case; it never panics on a truncated file.
- Reader acceptance against a real writer: a 60 s synthetic owner log written and read back yields the
  same sample count and the same first and last ticks.
- `compare` on a synthetic owner/observer pair yields the expected p50 and max within one quantile
  step; a gap (missing observer ticks) is reported as a gap and never interpolated.
- The grace window excludes exactly the samples inside 2 s after `own_spawn_done` or
  `ownership_gained`, and every exclusion is printed with its tick (observability tests row 12).
- `cargo bench -p sixm-telemetry --bench position_log_write` reports sample encode at or below 100 ns,
  so ten samples per tick stay inside 1 µs of the 1 ms frame (B1; derivation in
  [observability.md §2.4](../observability.md#24-the-game-thread-never-blocks-d15)).
- The writer never blocks the game thread: a stalled writer leaves `dropped > 0` and the caller
  responsive, the same contract as the log ring.

## Notes / references

- The header carries `protocol version` and the build's PE timestamp plus image hash, so a log from one
  build is never compared silently against another; the tool warns, it does not refuse
  ([observability.md §7.6](../observability.md#76-version-policy-and-failure-cases) has the policy for
  recordings; a position log is a measurement, not a replay input).
- Entity index and generation are the `sixm-common::id` fields (M3-015); the log stores them as two
  `u32` so the file survives a future widening of either field.
- The bot's view is not evidence: a bot writes the owner role only, one role per file, so the header's
  `role` byte stays honest ([observability.md §6.2](../observability.md#62-file-format)).
