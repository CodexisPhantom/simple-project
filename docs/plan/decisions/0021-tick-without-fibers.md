# ADR-0021: Tick carrier from build data, no OS fibers

## Status
Accepted; built without fibers. How often the carrier is called, and that a spawn needs no fiber, is measured in
the game ([#553](https://github.com/CodexisPhantom/simple-project/issues/553))

## Context
ViceHook ticks from a detour on the `PLAYER_PED_ID` handler, gated once per `GET_FRAME_COUNT`
value, and runs plugin scripts as Win32 fibers that may migrate between OS threads at `WAIT`
(`third_party/vicehook/src/core.cpp:336-337`, `:406-410`, `:629-635`). Spawning reads the script
thread from TLS (`third_party/vicehook/docs/SPAWNING.md:33`). Answers Q7 and Q10.

## Decision
- The tick carrier is a native handler named by id in build data; initially `PLAYER_PED_ID`.
- The carrier detour's fast path is one atomic compare plus the original call (<= 1 µs, initial).
  Measured on an Apple M3, without the two natives that are asked (`tick_fast_path`): 7 ns, and
  54 ns with the clock read before and after for `sixm_client_carrier_cost_ns`.
  Once per game frame it drains SPSC queues and runs a bounded, time-budgeted batch of native
  calls, inside the D15 1 ms client budget.
- No OS fibers. Script waits are Lua coroutines; multi-frame game work (spawning) is a polled state
  machine advanced each tick. Every native call runs synchronously inside the carrier, on the
  game's script thread; TLS is re-read per call, never cached across ticks.

## Consequences
- No TLS migration hazard. If spike 5 shows the async create natives need a fiber, the fiber is
  confined to `sixm-gta6` and resumed only on the carrier thread; this ADR is updated.

## Alternatives rejected
- Fibers per script (ViceHook): TLS migration hazard, 1 MiB stacks, hard to profile.
- Our own thread calling natives: natives require the game's script thread context.
