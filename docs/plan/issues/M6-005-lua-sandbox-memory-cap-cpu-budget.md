# Lua sandbox, memory cap and instruction budget

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/security, type/feature, status/provisional
- Size: M
- Depends on: M6-001, M1-010, M0-004
- Budget: B1 (<= 1 ms per frame), B5 (<= 16.6 ms CPU per tick)

## Context

One Lua 5.4 state per resource, built with a stripped standard library, a `load` and a
`collectgarbage` that refuse the dangerous options, a memory limit through mlua and a CPU budget through
an instruction hook ([ADR-0005](../decisions/0005-scripting.md),
[scripting.md](../scripting.md#42-sandbox-the-exact-list), [scripting.md](../scripting.md#43-memory-cap),
[scripting.md](../scripting.md#44-cpu-budget)). This is work-order step 4 and the foundation every later
M6 issue runs on. The numbers below are initial values that M1-010 replaces with measurements; the
sandbox list itself is not provisional.

## Scope

- `crates/core/scripting/src/lib.rs`, `error.rs`, `config.rs`: the crate skeleton, `#![forbid(unsafe_code)]`,
  and `Config` with the documented defaults of [scripting.md](../scripting.md#2-public-interfaces).
- `crates/core/scripting/src/vm.rs`: state creation, stdlib selection, registry keys, drop.
- `crates/core/scripting/src/sandbox.rs`: the strip and re-add passes, the `load` wrapper (text chunks
  only, `\x1b` refused with `bytecode chunks are refused`, `_ENV` forced, 1 MiB chunk cap), the
  `collectgarbage` wrapper, the `print` replacement, the filtered `debug.getinfo`, the `string.dump`
  and `math.random` handling, and the exhaustion wrappers of [scripting.md](../scripting.md#42-sandbox-the-exact-list):
  `string.rep`/`string.format` 1 MiB per-call result cap, 256-byte pattern cap on
  `find`/`match`/`gmatch`/`gsub`, `coroutine.create`/`wrap` counted against the 64-live cap, locked
  metatables on host userdata, and `__gc` finalisers run under the budget hook at teardown.
- `crates/core/scripting/src/budget.rs`: the instruction hook at `hook_stride`, the deadline check,
  per-resource accounting, the overrun sequence of
  [scripting.md](../scripting.md#44-cpu-budget) steps 1-5 and `TickReport::shortfall`.
- `crates/core/scripting/src/error.rs`: `ScriptError` construction from a Lua error, `ErrorKind`
  including `MemoryLimit`, `Budget`, `Sandbox`.
- `crates/core/scripting/benches/lua_call.rs` (`lua/host_call`) and `benches/vm.rs`
  (`lua/state_create`, plus the recorded idle-state memory figure).

## Out of scope

- The scheduler and `Wait` (M6-006); the generated globals (M6-020); the trace rendering and console
  output (M6-012).
- The script tick loop that calls `budget` once per tick: the server side is M6-006 plus the tick, the
  client side is M6-011.
- wasmtime limits through `StoreLimits` and epoch interruption: Later
  ([scripting.md](../scripting.md#11-the-later-wasmtime-host)).

## Acceptance criteria

- `cargo test -p sixm-scripting --test sandbox` asserts every removed global is absent and every kept
  one present, per the two tables of [scripting.md](../scripting.md#42-sandbox-the-exact-list);
  `load(string.dump(f))` fails with `bytecode chunks are refused`, `collectgarbage("stop")` is refused,
  and both refusals increment the violation counter.
- `cargo test -p sixm-scripting --test sandbox_debug` proves `debug.sethook` and `debug.getlocal` are
  absent while `debug.traceback()` still returns the resource's own trace, and that `getinfo` returns
  only the seven allowed fields.
- `cargo test -p sixm-scripting --test sandbox` also asserts the exhaustion guards: `string.rep("x", 2_000_000)`
  and a format width past 1 MiB are refused *before* allocation (counted as sandbox violations, host
  memory unchanged), a pattern argument over 256 bytes is refused, the 65th live `coroutine.create`
  errors while a closed coroutine frees its slot, nested `coroutine.resume` past 32 errors,
  `setmetatable` on a host userdata (state-bag handle) fails, and a script `__gc` that errors or
  resurrects its table still lets the state drop at stop.
- `cargo test -p sixm-scripting --test memory_cap` allocates past a 4 MiB cap and asserts the coroutine
  dies with a `memory limit exceeded (4 MiB)` `ScriptError` carrying a trace, and that the host survives
  and can start another state.
- `cargo test -p sixm-scripting --test cpu_budget` runs `while true do end` under a 10 000-instruction
  budget and asserts kind `budget-exceeded`, the reported line inside the loop, the coroutine not
  rescheduled, and the 5-in-30-ticks stop.
- `cargo bench -p sixm-scripting --bench lua_call` asserts in its own body that one host call is
  <= 1 µs and that a state is created in <= 1 ms; a failure is a test failure
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 4). The idle-state memory figure is
  printed and recorded in the issue, since it decides whether the 4 MiB client cap is sane.
- Worst-case C-call timing is measured, not assumed: a bench or recorded test runs the most
  expensive retained pattern match (`string.find` with a heavily starred pattern) on a 1 MiB subject
  and records its wall time in the pull request, since no instruction hook can preempt it
  ([scripting.md](../scripting.md#42-sandbox-the-exact-list), residual risk).
- The scripting slice respects the budgets it is handed: a test drives `TickReport::shortfall` by
  spending the client slice (0.4 ms) on synthetic work and asserts the tick returns with
  `shortfall: Some(..)` rather than running late.
- `cargo xtask layering` green and `sixm-scripting` has no `pub fn` outside the documented API.

## Notes / references

- [ADR-0038](../decisions/0038-luau.md) replaces Lua 5.4 by Luau: the instruction hook is an interrupt and a time
  budget, and the guards of [scripting.md §4.2](../scripting.md#42-sandbox-the-exact-list) stand where
  this issue names others.
- Spikes that can change this issue: M1-010. It decides the hook stride and the instruction counts
  (measured cost above 5 ns lowers the counts proportionally), whether the hook is inherited by
  coroutines (if not, the check moves to the resume path with a coarser stride), whether mlua's limit
  interacts correctly with `coroutine.close` and `__gc`, and whether the vendored Lua builds on the
  pinned toolchain ([scripting.md](../scripting.md#7-spike-dependencies),
  [scripting.md](../scripting.md#open-questions) questions 1-5). A different `mlua` pin reopens the
  backend choice as an ADR.
- Budget mapping: the server slice is 4 ms of B5's 16.6 ms, the client slice 0.4 ms of B1's 1 ms
  ([scripting.md](../scripting.md#44-cpu-budget)); both are initial and tuned in M9 and by M1-010.
- M0-004 supplies the criterion harness and the CI gate; without it the bench assertions run only
  locally.
- `vm.rs` sets `math.random` from the host RNG per state; the RNG is `sixm-common`'s or the host's,
  which the plan does not name — open question.
