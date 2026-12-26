# ADR-0020: Prevent faults in game memory, never resume after one

## Status
Accepted; spike 2 confirmed the image, and what a call and a spawn do in the game is measured in
[#553](https://github.com/CodexisPhantom/simple-project/issues/553). Amended 2026-12-25 (#504): the vectored handler acts on
faults in SixM's own module only.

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
- The handler acts only when the fault address is inside SixM's own module. Every other fault it
  passes on at once. An unhandled-exception filter of SixM records those that nobody handled, the
  same way, then calls the filter that was there before.
- SixM does not stop others from recovering their own faults. The layers do, in handlers that come
  after ours: they emulate console and AMD-only instructions, and catch faults that they expect.
  Ending the process at the first chance killed a game that would have gone on.

## Consequences
- A bad pointer chain becomes a logged `Err`, not a crash; an unexpected native fault is a crash
  ([observability.md](../observability.md)).
- A call from SixM into the game that faults has its address in the game, so it counts as a fault
  outside our module. So does a fault in code that SixM wrote into memory of its own, such as a
  detour trampoline.
- When the layer or the game sets its own unhandled-exception filter after ours, ours is not called
  and there is no SixM dump for a fault outside our module. SixM does not hook
  `SetUnhandledExceptionFilter` to prevent this.

## Alternatives rejected
- `IsBadReadPtr`: racy, consumes guard pages, deprecated.
- C SEH shims (`microseh`-style crates): C code in SixM, against [ADR-0003](0003-rust-only.md).
- Resume after a fault: leaves the game in an unknown state.
