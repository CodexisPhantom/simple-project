# Spike 1: DLL loaded by larp, worker thread, log, minidump

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-host, type/spike, platform/windows
- Size: M
- Depends on: M0-001, M0-010
- Budget: none

## Context

The client DLL is the only way SixM enters the game process (D13). larp loads every `.dll` and `.asi`
in three mods folders with `LoadLibraryW`, on the process main thread, **under the loader lock**,
**before the game image is mapped** and before any D3D12 device exists
([third-party.md § Mods loader](../research/third-party.md#mods-loader-appslarpsrcmodsrs);
`third_party/larp/apps/larp/src/mods.rs:29-44`, `apps/larp/src/main.rs:270-283`). Three facts in the
plan rest on that reading and none has been run: that a Rust DLL built on the pinned stable toolchain
loads and stays resident there, that a crash inside it leaves a `.dmp` that WinDbg can symbolicate, and
that the loader-lock window is detectable ([observability.md §3.2](../observability.md#32-the-vectored-handler),
[§3.3](../observability.md#33-the-dump), [§3.5](../observability.md#35-crash-inside-the-loader-lock-window)).
This is also the cheapest place to prove `retour::RawDetour` works on stable, which is R10 and
[ADR-0023](../decisions/0023-detours.md).

Everything here is throwaway code behind a `spike` cargo feature, deleted at M1 exit
([M1-013](M1-013-re-plan-after-spikes.md)). There is no new crate: the layering check admits crates only
under `apps/`, `crates/core/` and `crates/adapters/` ([00-context.md §5.4](../../bootstrap/00-context.md)).

## Scope

- `apps/client/src/lib.rs`: `DllMain` that stores `HINSTANCE`, calls `CreateThread` and returns `TRUE`;
  nothing else runs there ([game-adapter.md §3](../game-adapter.md#3-entering-the-process)).
- `crates/adapters/host/src/attach.rs`: named mutex `Local\SixM.client` so a second copy goes inert,
  worker bring-up, DLL full path and version logged (Q15 in [answers-A.md](../../bootstrap/answers-A.md)).
- `crates/core/telemetry/src/crash/record.rs`: reuse M0-010's formatter; add only the `role` and
  `phase` values this spike writes.
- `crates/adapters/host/src/crash.rs`, `crates/adapters/host/src/crash/vectored.rs`,
  `crates/adapters/host/src/crash/dump.rs`, `crates/adapters/host/src/crash/loader_window.rs`:
  `AddVectoredExceptionHandler(1, …)` from the worker, the pre-created crash thread, `MiniDumpWriteDump`
  resolved through `GetProcAddress(LoadLibraryW("dbghelp.dll"))` at arm time, the free-space guard, the
  bounded 5 s wait, and the loader-window atomic read by the handler.
- `crates/adapters/host/src/status.rs`: atomic write of the phases up to `in_game`
  ([observability.md §4](../observability.md#4-the-client-status-file-q15)). This is the write half of
  the observability P5 row 8; the launcher read half stays [M5-007](../milestones.md#m5--launcher-v1).
- `crates/adapters/host/src/detour.rs`: one `retour::RawDetour` on a harmless imported function plus a
  counter, to prove the crate links and fires on stable with the toolchain file unchanged.
- A developer-mode flag that raises `EXCEPTION_ACCESS_VIOLATION` on demand, and a second that faults
  inside the `DllMain` window.

## Out of scope

- Image discovery, the native scan, the tick carrier, the present and input hooks: spikes 2, 3, 7, 9.
- A separate `sixm-crash-writer` process: only if the measurement forces it
  ([observability.md P7](../observability.md#p7-spike-dependencies), its row 2).
- Symbol server setup, the launcher's stale-DLL dialog, the release `panic = "abort"` profile.
- Any fix to a layer's folders: the spike copies the DLL by hand, nothing is installed (R5).

## Acceptance criteria

- In-game on larp: with the DLL in `%LOCALAPPDATA%\larp\mods`, `logs\client\client-<pid>.<date>.log`
  contains the worker's first line with the DLL full path and version, and the status file reaches phase
  `in_game`. Both facts written into [observability.md §3](../observability.md#3-client-crash-handling)
  and [§4](../observability.md#4-the-client-status-file-q15).
- In-game: a renamed second copy of the DLL logs one line and stays inert; exactly one worker thread and
  one log file, recorded in §4.
- `cargo test -p sixm-host` on `x86_64-pc-windows-msvc` includes
  `crash::loader_window::tests::window_is_set_only_inside_dllmain`, proving the atomic is set for the
  duration of `DllMain` and clear afterwards.
- In-game: an induced access violation writes `dumps\client-<pid>-<start>.dmp`, the record says
  `dump=written path=… bytes=…`, and the file opens in WinDbg with our PDB and one of our frames on the
  stack. The **measured dump size** is recorded in
  [observability.md §3.3](../observability.md#33-the-dump) against the 30 MB budget, with the budget
  raised or `WithThreadInfo` dropped if it does not fit (P7 row 1).
- In-game: a fault raised inside `DllMain` produces `loader_lock_window=1` and
  `dump=skipped_loader_lock`, and no `.dmp`; the record's wording is checked against the launcher's
  message ([observability.md §3.5](../observability.md#35-crash-inside-the-loader-lock-window)).
- `cargo test -p sixm-host` includes `detour::tests::raw_detour_calls_through_trampoline`, and the
  workspace builds with the committed `rust-toolchain.toml` unchanged, so
  [ADR-0023](../decisions/0023-detours.md) is confirmed or amended in its Status line.
- Written result: a "Spike 1 result" subsection in the named observability sections and the first
  paragraph of [game-adapter.md §3](../game-adapter.md#3-entering-the-process), listing the measured dump
  size, whether `MiniDumpWriteDump` from a non-faulting thread completed (observability open question 1),
  and whether the loader window was detected. It answers Q14 of [answers-A.md](../../bootstrap/answers-A.md)
  for the detour half, shared with [M1-003](M1-003-tick-carrier-and-election.md) and
  [M1-012](M1-012-proton-spikes.md).

## Notes / references

- The objects to close are `EXCEPTION_ACCESS_VIOLATION` from our own code and the loader-lock window. A
  fault in the *layer's* code proves nothing about our handler.
- Only these calls are safe inside the handler: static atomics, the preallocated buffer, `WriteFile`,
  `FlushFileBuffers`, `SetEvent`, `WaitForSingleObject`, `GetCurrentThreadId`,
  `GetSystemTimeAsFileTime` ([observability.md §3.2](../observability.md#32-the-vectored-handler)). No
  `format!`, no `Mutex`, no tracing macro.
- Sizing contradiction to settle at re-plan: game-adapter work order row 1 sizes this **S**, while
  observability P5 rows 6-8 are **M + S + M** for the same code. This issue carries rows 1, 6, 7 and the
  write half of 8 at size M, with the status file limited to the phases and the atomic replace the spike
  needs; if the dump path fights back, the status file becomes its own issue when M1 is re-planned.
- Owner label: dev-a. The crash path lives in the same crate as the hooks, and
  [risks.md](../risks.md) gives dev A the game side.
- If the dump deadlocks, the fallback order is: crash thread first, Windows Error Reporting
  `LocalDumps` second, a separate writer process last (observability P7 row 2).
