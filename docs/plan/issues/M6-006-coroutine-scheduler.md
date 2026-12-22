# Coroutine scheduler: `CreateThread`, `Wait`, timeouts

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-020
- Budget: B5 (<= 16.6 ms CPU per tick), B1 (<= 1 ms per frame)

## Context

A SixM thread is a queue entry, not a kernel stack: `CreateThread` creates a Lua coroutine, `Wait(ms)`
yields it with an earliest resume time, and the host resumes it on the server tick or the game frame
([ADR-0021](../decisions/0021-tick-without-fibers.md),
[scripting.md](../scripting.md#45-the-scheduler)). No OS fibers anywhere, which is what makes the tick
budget enforceable and what M1-010 measured. This is work-order step 6; it is also the mechanism the
client uses to hide the asynchronous spawn (M6-011, R2).

## Scope

- `crates/core/scripting/src/scheduler.rs`: threads, due queue (deadline order, ties by creation order),
  earliest-resume arithmetic rounded up to a tick boundary, `Wait(0)` as next-tick, `SetTimeout`,
  `ClearTimeout`, per-resource thread cap, teardown that closes every coroutine, the error path of
  [scripting.md](../scripting.md#45-the-scheduler).
- `crates/core/scripting/src/events.rs` and `host.rs`: the `timers` glue entry points that reach the
  scheduler (`CreateThread`, `Wait`, `SetTimeout`, `ClearTimeout`, `GetGameTimer`), with `Wait` outside
  a thread as a host error naming that fact.
- `crates/core/scripting/benches/scheduler.rs`: `scheduler/resume_wait`.
- The resume loop `TickReport` reports on: `threads_resumed`, `threads_killed`, `cpu`, `shortfall`.

## Out of scope

- The instruction hook and the deadline check: M6-005. This issue consumes them.
- Local and net event dispatch: M6-021, M6-007.
- The client's per-frame driver and its carrier gate: M6-011.
- A DAP debugger that suspends a coroutine: Later
  ([scripting.md](../scripting.md#76-debugger-over-the-debug-adapter-protocol)).

## Acceptance criteria

- `cargo test -p sixm-scripting --test scheduler` asserts due-queue order, ties broken by creation
  order, `Wait(0)` resuming on the next tick and never in the same tick, a `Wait(100)` at 30 Hz resuming
  between 100 and 133 ms later, `Wait` outside a thread being a host error, a thread that errors being
  dropped and never resumed, and teardown closing every coroutine. Luau has no `__gc`
  ([ADR-0038](../decisions/0038-luau.md)): the test looks at what the host holds.
- `cargo test -p sixm-scripting --test scheduler_100` runs 100 threads at 30 Hz for one second and
  asserts order and deadlines are kept, and that no thread is resumed twice in one tick.
- `cargo bench -p sixm-scripting --bench scheduler` asserts in its body that one resume-then-wait switch
  is <= 2 µs and that 64 resumes stay <= 128 µs
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 6), which is 3% of the server slice.
- The thread cap of 64 is enforced: the file itself is one while it runs, so a test that creates 64
  threads from it gets a host error on the 64th.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: M1-010 (the per-resume cost and whether the hook survives a
  coroutine switch). M1-003 changes the client side of the same queue (how often the carrier fires) and
  is handled in M6-011; M1-005 changes the spawn wrapper that uses `Wait`, also M6-011.
- Budget mapping: 64 × 2 µs is 128 µs, 3% of the 4 ms server scripting slice and 32% of the 0.4 ms
  client slice — the client number is why client resources default to 0.05 ms per tick and fewer
  threads in practice ([scripting.md](../scripting.md#44-cpu-budget)).
- `SetTimeout`/`ClearTimeout` share the due queue but are not threads; the plan puts them in `timers`
  without a separate module, so they live here.
- Open question: whether a resumed thread that yields again in the same tick counts against the
  per-tick work limit as one resume or two. The plan says "each due coroutine is resumed at most once",
  so no; recorded here so the test asserts the intended reading.
