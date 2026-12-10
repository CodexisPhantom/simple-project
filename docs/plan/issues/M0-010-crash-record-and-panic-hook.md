# Crash record and panic hook in `sixm-telemetry`

- Milestone: M0 — Foundation
- Labels: owner/dev-a, area/sixm-telemetry, type/feature
- Size: S
- Depends on: M0-007
- Budget: none

## Context

A crash must leave evidence next to the logs, and one artefact has to work when the other cannot
([observability.md §3.1](../observability.md#31-shape)). The crash record is the one that always works:
line-oriented `key=value`, ASCII, at most 16 KiB, written from a buffer prepared at startup so the
writing path allocates nothing ([observability.md §3.4](../observability.md#34-the-crash-record)). It is
also the file a user pastes into a report when the dump is too large to send, and the file the launcher
reads to explain a crash (Q9 in [answers-A.md](../../bootstrap/answers-A.md)).

The other four binaries install a panic hook only: same record format, the panic message and location,
and an aborted-versus-unwound marker, no minidump in v1
([observability.md §3.6](../observability.md#36-the-other-binaries)). This issue builds the record and
the hook; the vectored handler and the dump are M1 spike 1 work in `sixm-host`
([ADR-0020](../decisions/0020-fault-policy.md)).

## Scope

- `crates/core/telemetry/src/crash.rs`: the record buffer, `record()` accessors for the fields any caller
  can fill, and `write_now()`.
- `crates/core/telemetry/src/crash/record.rs`: the fixed key layout of §3.4, the pre-opened handle, the
  16 KiB cap, and the formatter that omits a section instead of writing it empty.
- `crates/core/telemetry/src/crash/panic_hook.rs`: `install(role)`; message, location, role, pid, build
  version and the abort marker.
- `crates/core/telemetry/src/paths.rs`: use `dump_dir(role)` and the
  `dumps/<role>-<pid>-<start-unix>.txt` naming from §2.3.
- `apps/server/src/main.rs` and `apps/bot/src/main.rs`: `install(Role::Server)` and `install(Role::Bot)`
  as the first statement of `main`, before config and logging.

## Out of scope

- The vectored exception handler, the crash thread, `MiniDumpWriteDump`, the free-space guard and the
  loader-lock window: `sixm-host`, M1 spike 1.
- The register dump, `log_tail`, `metrics_tail` and `position_tail` sections of the record: the fields
  exist in the layout, but the paths that fill them arrive in M1, M0-008 and M3.
- A server minidump: decided no in v1 by [ADR-0028](../decisions/0028-server-crash-record.md)
  (crash record always; Linux core dumps are the operator's choice); §3.6 implements it.
- Wiring the launcher and the services binary: those apps do not exist yet (M5, M8); see Notes.

## Acceptance criteria

- `cargo test -p sixm-telemetry` includes `crash::record::tests::record_parses_to_documented_keys`: a
  record built from known values parses back to every key of §3.4 that the panic path fills, and the
  keys it cannot fill are absent rather than present and empty.
- `cargo test -p sixm-telemetry` includes `crash::panic_hook::tests::hook_writes_message_and_location`:
  with the hook installed and a panic caught, the file exists under a temp `dump_dir`, carries the panic
  message, the `file:line` location and `aborted=0`.
- `cargo test -p sixm-telemetry` includes `crash::record::tests::record_is_capped_at_16_kib`, proving a
  long log tail is truncated at the documented bound.
- `cargo test -p sixm-telemetry` includes `crash::record::tests::abort_marker_is_one_when_aborting`, so
  the abort case is covered without a process that actually aborts (a test binary cannot set
  `panic = "abort"`).
- Manual check: an induced panic in `cargo run -p sixm-server` writes
  `dumps/server-<pid>-<start>.txt` with exit code 101, and the console prints the path.
- `cargo test -p sixm-telemetry` is green on Linux and Windows; the crate keeps `#![forbid(unsafe_code)]`
  and contains no Windows type, so the record is shared with the M1 handler unchanged.

## Notes / references

- The record layout is shared with the vectored handler, which runs inside a faulting thread. Keep
  `record.rs` free of Windows types and of allocation, so the M1 handler can call the same formatter
  after filling its own fields.
- Wiring deferred, and a contradiction in the source doc: P5 row 5 says the hook is wired into
  "server, bot, launcher, services", but `apps/launcher` arrives in M5 and `apps/services` in M8
  ([milestones.md](../milestones.md#m5--launcher-v1)). This issue wires the two that exist; the other
  two follow in their own milestones.
- The client DLL's release profile sets `panic = "abort"` (§3.6) because unwinding across the
  `extern "system"` boundary is undefined; the hook runs before the abort, which is why the marker is
  part of the format now rather than later.
- Decision refs: [ADR-0020](../decisions/0020-fault-policy.md) owns the fault policy this file
  implements; D7 forbids putting tokens, keys or payloads into a record, and §2.5 lists the same rule
  for logs.
