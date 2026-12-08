# ADR-0020: Prevent faults in game memory, never resume after one

## Status
Accepted (pending M1 spikes 2, 4, 5)

## Context
ViceHook and Kerosene wrap native calls and pointer reads in SEH
(`third_party/vicehook/src/core.cpp:730-736`, `third_party/Kerosene/src/wallet.cpp:13-15`).
Stable Rust has no SEH, and unwinding from a vectored handler through foreign frames is undefined
behaviour. Answers Q9 in `docs/bootstrap/answers-A.md`.

## Decision
- `sixm-gta6` reads game memory only through its `memory` module, which bounds-checks against the
  game image or a region confirmed readable by `VirtualQuery` (cached per region).
- Natives are called only with argument counts from build data; entity handles are checked with
  `DOES_ENTITY_EXIST` (or the build's equivalent) before use.
- A vectored exception handler in `sixm-host` writes a minidump and a log line, then lets the
  process crash. SixM never resumes execution after an access violation in game code.

## Consequences
- A bad pointer chain becomes a logged `Err`, not a crash; an unexpected native fault is a crash
  with a dump ([observability.md](../observability.md)).

## Alternatives rejected
- `IsBadReadPtr`: racy, consumes guard pages, deprecated.
- C SEH shims (`microseh`-style crates): C code in SixM, against [ADR-0003](0003-rust-only.md).
- Resume after a fault: leaves the game in an unknown state.
