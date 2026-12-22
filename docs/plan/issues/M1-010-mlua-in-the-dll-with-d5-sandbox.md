# Spike 10: mlua in the DLL with the D5 sandbox

- Milestone: M1 — Research spikes
- Labels: owner/dev-b, area/sixm-scripting, type/spike, platform/windows
- Size: M
- Depends on: M1-003
- Budget: B1 (≤ 1 ms per frame), B3 (≤ 150 MB extra client RAM)

## Context

The client runs Lua for resources sent by a server, which is the worst place to be wrong: R9 is sandbox
escape on players' machines, and every CPU and memory number in
[scripting.md §4.3 and §4.4](../scripting.md#43-memory-cap) is derived from the budget rather than
measured. Three specific unknowns decide whether the design survives contact: the baseline memory of one
sandboxed state against the 4 MiB client cap, the cost of a host call round trip against the ≤ 1 µs
target, and the cost of the instruction-count hook at a 10,000-instruction stride. The hook also has to
be inherited by coroutines, or the budget has a hole
([scripting.md §4.2](../scripting.md#42-sandbox-the-exact-list)).

## Scope

- `crates/core/scripting/src/vm.rs`: one `Lua` per resource with `Lua::new_with(StdLib::…, LuaOptions)`,
  registry keys, drop behaviour.
- `crates/core/scripting/src/sandbox.rs`: the strip and re-add passes exactly as §4.2 lists them, the
  `load` wrapper that refuses bytecode, the `collectgarbage` wrapper, the `print` sink.
- `crates/core/scripting/src/budget.rs`: the memory limit, the instruction hook with the deadline check,
  per-resource accounting, the stop policy on repeated overruns.
- A throwaway client host behind the `spike` feature in `apps/client/src/lib.rs`: create one state,
  install the sandbox and the hook, resume one coroutine per carrier tick from
  [M1-003](M1-003-tick-carrier-and-election.md)'s batch, and expose three callable host functions
  through `mlua` (a no-op, one that converts arguments, one that returns a table).
- `crates/core/scripting/benches/lua_call.rs` and the memory probe.
- A set of probe scripts: a tight loop (to measure instruction cost), a `Wait`-style yield/resume cycle,
  a coroutine that tries to remove the hook, a chunk that tries `os.execute` / `io` / `load` with a
  bytecode prefix, and an allocation past the cap.

## Out of scope

- The WIT API, the generator, the scheduler, events, exports, state bags and the client resource host:
  M6, and [M6-011](../milestones.md#m6--scripting-v1).
- The server side of the same numbers: measured again on the server in M6, this spike sizes the client.
- Fuzzing the host boundary: M6-018.
- Fixing a Lua interpreter cost that is too high by changing language: D5 is locked; a result that
  leaves the design broken reopens the backend as an ADR.

## Acceptance criteria

- **Measured baseline memory of one empty sandboxed state** (RSS delta and `collectgarbage("count")`),
  recorded in [scripting.md §4.3](../scripting.md#43-memory-cap)'s last row with the client cap
  re-derived from it.
- **Measured host call round trip** (acquire the state, convert arguments, dispatch, return), p50 and
  p99 from the bench and from the in-game tick, recorded in
  [scripting.md §4.4](../scripting.md#44-cpu-budget)'s last row against the ≤ 1 µs target.
- **Measured instruction cost** per Lua bytecode instruction from the tight-loop probe, and the measured
  hook overhead per 10,000-instruction stride; both recorded in §4.4, with the per-tick instruction
  budgets (100,000 server, 10,000 client) re-derived from the measurement instead of the assumed 5 ns.
- The hook is proven to survive coroutines: the probe coroutine that tries to escape the budget is
  stopped by the hook, and the record says whether inheritance came for free or needed a per-resume
  install. Answers [scripting.md open question 1](../scripting.md#open-questions) and the hook row of
  [security.md §7](../security.md#7-spike-dependencies).
- The sandbox list is verified item by item: `load` refuses a `\x1b`-prefixed chunk and counts it,
  `collectgarbage("stop")` is refused, `os.execute`, `io`, `package` and `debug.sethook` are absent, and
  a refusal is counted as a sandbox violation. Recorded in §4.2 as "verified on the pinned toolchain".
- `cargo bench -p sixm-scripting --bench lua_call` runs on the Windows runner, and vendored Lua builds on
  the pinned stable toolchain (the `rust-toolchain.toml` is unchanged).
- Written result: a "Spike 10 result" subsection in [scripting.md §4.2, §4.3 and §4.4](../scripting.md#4-the-lua-host)
  with the four measurements, the hook-inheritance verdict and the toolchain verdict;
  [ADR-0005](../decisions/0005-scripting.md) confirmed or amended in its Status line (Lua 5.4 through
  `mlua`, sandbox shape), and [ADR-0015](../decisions/0015-performance-budgets.md)'s client share of the
  frame budget for scripting restated if the numbers move it.

## Notes / references

- [ADR-0038](../decisions/0038-luau.md) replaces Lua 5.4 by Luau: measure the interrupt where this issue names the
  instruction hook.
- This issue creates `crates/core/scripting` a milestone early: M6 step 4 needs the numbers, and the
  crate is in the tree of [00-context.md §5.1](../../bootstrap/00-context.md). Everything not listed in
  Scope stays absent, and the crate doc says so.
- Every memory number in §4.3 is a share of B3. If the baseline state does not fit well below 4 MiB, the
  client per-resource cap is wrong, and that is the finding, not a reason to raise B3.
- The instruction hook cannot be a per-instruction clock read: it compares a counter and a clock at a
  stride (§4.4). Measure both halves separately.
- Owner label: dev-b. The sandbox is a server-side security control that happens to run in the DLL, and
  [risks.md](../risks.md) gives R9 to dev B.
