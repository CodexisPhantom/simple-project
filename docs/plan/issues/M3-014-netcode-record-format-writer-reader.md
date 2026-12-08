# Netcode record format, writer ring and reader

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, type/feature
- Size: M
- Depends on: M3-001, M3-003, M0-007
- Budget: B8 (0 allocations per tick in steady state; the recorder is off the D15 budgets and must not stall the socket)

## Context

A network bug that only reproduces on a player's machine is not debuggable without a capture. The
record format is the artefact the whole determinism story rests on: replay, the load test's realistic
input, and the divergence report all read it
([observability.md §7](../observability.md#7-netcode-record-and-replay)).

The design decisions are already made and each has a reason worth keeping: payloads are recorded
**after** QUIC decryption, so a capture needs no keys and a replay feeds the same plaintext the
pipeline saw; the payload cap is `TARGET_DATAGRAM_PAYLOAD` (640 B), so a record is at most 656 B and a
4096-record ring is at most 2.7 MB; two version numbers are kept apart, `format_version` for the file
layout and `protocol_version` for what the bytes mean, because a reader change and a wire change fail
differently ([observability.md §7.2](../observability.md#72-file-format),
[§7.6](../observability.md#76-version-policy-and-failure-cases)).

## Scope

- `crates/core/net/src/record.rs`: `RecordHeader`, `RecordKind`, `RecordConfig`, error type, the
  enable/disable handle the transport holds.
- `crates/core/net/src/record/format.rs`: the 128-byte header and the 16-byte frame header, magic
  `SIXMSREC`, the two version constants, the flag bits (truncated by cap, dropped records, stopped on
  error).
- `crates/core/net/src/record/writer.rs`: the 4096-record ring, the writer thread, the `--record-max-mb`
  cap, the drop-and-count policy when the ring is full.
- `crates/core/net/src/record/reader.rs`: header validation matrix and frame iteration, including the
  refusal texts and exit codes of §7.6.
- `crates/core/net/benches/record_write.rs`.
- Enabling the recorder at the transport seam (`crates/core/net/src/quic.rs` and
  `crates/core/net/src/transport.rs`) and in `apps/server/src/main.rs` and `apps/bot/src/run.rs`.

## Out of scope

- `ReplayTransport`, `VirtualClock` and the divergence report (M3-020).
- The determinism digest and `cargo xtask lints` (M3-021).
- The bot's `--record` and `--replay` command-line drivers (M3-022); this issue exposes the seam and a
  config, not the UX.
- The launcher's export and redaction pass (M5); the client-side enable point in `sixm-client-core`,
  which does not exist before M4.

## Acceptance criteria

- Unit tests: the header validation matrix — wrong magic, `format_version` 2 against this build's 1,
  a different `protocol_version`, a file shorter than the header, and a frame length overrun — each
  refuses with the exact message of
  [observability.md §7.6](../observability.md#76-version-policy-and-failure-cases) and the documented
  exit code (3, 4, and the generic refusal).
- A 641-byte payload is refused by the writer before it reaches the ring, and a 640-byte payload is
  accepted and read back byte for byte.
- Ring overflow sets the "had dropped records" flag, increments a drop counter, and never blocks the
  caller; a test stalls the writer thread and asserts the transport keeps running.
- A capture written by the server and a capture written by a bot of the same session both validate with
  the reader and report their `capture role` byte correctly (0 client, 1 server).
- `cargo bench -p sixm-net --bench record_write` reports a record into the ring at or below 200 ns on
  the caller and ring-to-file throughput at or above 50 MB/s. Derivation: a client capture is about
  400 kB/min ([observability.md §7.3](../observability.md#73-size-estimate)), so 50 MB/s is 125x more
  than needed; the number exists to prove the recorder cannot stall the socket, not because D15 budgets
  the network thread.
- The ring size, cap and drop counters are visible in the metrics snapshot, and a recording run reports
  bytes written and records dropped in its summary.
- `cargo test -p sixm-net`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo xtask layering` pass.

## Notes / references

- Enabling the recorder on the client is listed in observability work order row 15, but the client's
  enable point is `sixm-client-core`'s connect path, which lands in M4. This issue builds the seam and
  proves it on the server and the bot; the client hook rides with M4's connect issue. Flagged so the
  row is not read as "client capture works at the end of M3".
- §7.6's rule that a *server* capture replayed across game builds is refused, while a client capture
  warns, is enforced in M3-020's replay path; this issue only stores the build id in the header.
- `crates/core/net/benches/` is listed in
  [networking.md §1](../networking.md#1-crates-and-modules) as "datagram send, stream framing";
  `record_write` is named by [observability.md §P6](../observability.md#p6-tests-and-benches). Both are
  legitimate; no conflict to resolve.
