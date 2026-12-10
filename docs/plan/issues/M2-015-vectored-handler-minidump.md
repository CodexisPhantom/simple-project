# Vectored exception handler with minidump

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: S
- Depends on: M1-001, M0-010, M0-007
- Budget: none

## Context

[ADR-0020](../decisions/0020-fault-policy.md) is blunt: SixM never resumes execution after an access
violation in game code. A vectored handler writes a minidump plus one `tracing` error and lets the
process die; there is no SEH shim, no `IsBadReadPtr` and no `catch_unwind` around game calls. M1
spike 1 proved a dump is producible from a DLL inside a layer, and
[observability.md §3](../observability.md#3-client-crash-handling) fixes the record, the dump type
and the loader-lock window. This issue is the production handler for the game process; a crash with
no dump is an unactionable bug report for the whole of M4.

## Scope

- `crates/adapters/host/src/crash.rs` (arm policy and crash-thread wiring) with
  `crash/vectored.rs` (the handler), `crates/adapters/host/src/crash/dump.rs` (the dump write and the
  free-space guard) and `crates/adapters/host/src/crash/loader_window.rs` (the `DllMain` window), per
  [observability.md P1](../observability.md#p1-crates-and-modules); the "then crash" policy lives in
  `crash.rs`.
- `crates/adapters/host/src/attach.rs`: arm the handler on the worker before any detour is installed.
- `crates/adapters/host/src/config.rs`: `dump dir` and the `SIXM_DUMP=0` switch.
- `sixm-telemetry`: reuse the crash record and paths the M0 issues provide; no new file here.

## Out of scope

- The crash record format and the panic hook: M0-010.
- A separate crash-writer process: only if M1-001 says `MiniDumpWriteDump` deadlocks, which is an
  [observability.md P7](../observability.md#p7-spike-dependencies) branch and would be a follow-up.
- Server-side dumps: none in v1 ([ADR-0028](../decisions/0028-server-crash-record.md)); the server writes a panic crash record (M0-010) and a Linux core dump is the operator's choice.

## Acceptance criteria

- In game, a deliberate fault in our own code produces a `.dmp` in the configured dump directory that
  loads in WinDbg with our symbols, plus exactly one error log line naming the exception code and the
  dump path; recorded as an M2 entry in
  [observability.md P6](../observability.md#p6-tests-and-benches).
- In game, the process terminates after the handler runs; no SixM code path continues
  (review check on the handler body: it ends in `TerminateProcess`).
- A fault inside the `DllMain` loader-lock window produces a record with `skipped_loader_lock` and no
  dump, so a dump is never written from under the loader lock.
- `cargo test -p sixm-host` includes `dump_is_skipped_below_the_free_space_floor` and
  `dump_switch_off_writes_only_the_record` (`SIXM_DUMP=0`), both over a fake dump writer.
- `cargo clippy -p sixm-host --all-targets --target x86_64-pc-windows-msvc -- -D warnings` is clean
  and the handler is the only file carrying `extern "system"` with a hand-written signature.

## Notes / references

- Open question ([observability.md OQ1](../observability.md#open-questions)): whether
  `MiniDumpWriteDump` from a non-faulting thread is alive inside the game process. M1-001 answers; a
  "no" moves the dump to a helper process and changes this issue, not the policy.
- Open question ([observability.md OQ2](../observability.md#open-questions)): the real dump size with
  `Normal | WithThreadInfo | WithUnloadedModules`. B3 is ≤ 150 MB, so a large dump is transient but the
  free-space floor is set from the measurement.
- Resolved: [game-adapter.md §1](../game-adapter.md#1-crates-and-modules) now names the same split as
  [observability.md P1](../observability.md#p1-crates-and-modules) —
  `src/crash.rs`, `src/crash/vectored.rs`, `src/crash/dump.rs`, `src/crash/loader_window.rs` —
  and this issue follows it. There is no `fault.rs`.
- Decision refs: [ADR-0020](../decisions/0020-fault-policy.md), D15, R1.
