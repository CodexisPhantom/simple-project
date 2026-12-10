# Client scripting host in the DLL

- Milestone: M6 — Scripting v1
- Labels: owner/dev-a, area/scripting, area/client, platform/windows, type/feature, status/provisional
- Size: M
- Depends on: M6-020, M2-001, M2-009, M2-012, M1-003, M1-005, M1-010
- Budget: B1 (<= 1 ms per frame)

## Context

The client half of scripting: a `ClientApi` implemented over `sixm-game-api`, the `entities` functions, the
spawn tickets, the yielding `CreatePed`/`CreateVehicle` wrappers, and the script tick driven by the tick
carrier ([scripting.md](../scripting.md#45-the-scheduler), [scripting.md](../scripting.md#2-public-interfaces),
[ADR-0021](../decisions/0021-tick-without-fibers.md),
[game-adapter.md](../game-adapter.md)). The wrapper is the one place M6 changes the FiveM feel on purpose:
the Lua call yields its coroutine until the polled spawn state machine reports ready, so the author writes
a blocking call and no frame blocks (R2). This is work-order step 15, and the only M6 issue owned by dev A.

## Scope

- `crates/core/scripting/src/host.rs`: `LuaHost::client`, the per-frame tick entry point, the script slice
  accounting and `TickReport` returned to the carrier body.
- `crates/core/scripting/src/events.rs` / `host.rs`: the client send path for net events (M6-007's client
  side), and the UI bridge stub the `ui` interface needs at start.
- The `ClientApi` implementation over `sixm-game-api`: position, heading, velocity, health, vehicle, seat,
  `InvokeNative` behind `game.native`, each through the trait, no native id outside it.
- The `entities` glue and the spawn wrappers: `CreatePed`/`CreateVehicle` return a ticket, the Lua wrapper
  yields until `entities.spawn_status` is ready or failed, `DeleteEntity` behind `game.spawn`.
- `crates/core/scripting/benches/tick.rs`: `tick/idle` for 8 client resources.
- The carrier gate: one script tick per game frame, compared through `GET_FRAME_COUNT`
  ([ADR-0021](../decisions/0021-tick-without-fibers.md)); a second invocation in the same frame is the fast
  path.

## Out of scope

- The carrier detour and the script-thread election themselves: M2-009. The spawn state machine, late-pin
  list and native calls: M2-012. This issue consumes both.
- The server side of the same host: M6-004 and M6-006.
- UI frames, origins and the compositor: M7.
- `http.request`, `require` and the FiveM compatibility shim: absent in v1
  ([scripting.md](../scripting.md#6-fivem-concepts-kept)).

## Acceptance criteria

- `cargo test -p sixm-scripting --test client_host` runs against the fake `ClientApi` of M3-008's
  `sixm-bot` and asserts the spawn ticket state machine: a ticket in flight, ready, failed, and a
  `Wait`-ed wrapper resuming exactly once.
- In-game check, recorded in the M6 exit report with build id and layer: a client resource spawns a ped,
  moves it 10 m, deletes it, three runs in a row, with `sixm_client_spawn_pins_leaked_total` still 0
  (answers-A Q12).
- `cargo bench -p sixm-scripting --bench tick` asserts `tick/idle` <= 50 µs for 8 client resources, and the
  same figure is asserted in game because the bot cannot show the real carrier's jitter
  ([scripting.md](../scripting.md#6-tests-and-benchmarks)).
- The client slice holds: with a busy resource the scripting tick stays inside 0.4 ms of B1's 1 ms, shown
  by `sixm_client_script_cpu_us` in the metrics line and by the frame-time histogram of a 60 s session.
- A second carrier invocation in one frame returns without resuming anything: asserted by a test that
  double-ticks the host and observes `threads_resumed == 0`.
- `cargo clippy --target x86_64-pc-windows-msvc -p sixm-client -p sixm-scripting -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: M1-003 (the carrier may fire more than once per frame, or not in
  menus; then client budgets are per carrier invocation and the profiler reports per tick), M1-005 (if the
  async create needs a fiber, the wrappers become a polling idiom and §6's row changes; the WIT ticket API
  is unaffected), M1-010 (host-call cost, which decides how many calls fit in 1 ms).
- Why no fibers: [ADR-0021](../decisions/0021-tick-without-fibers.md) and answers-A Q10; ViceHook's remark
  that fibers move between OS threads at `WAIT` is `research/third-party.md` gotcha 15, the reason anything
  reading TLS would have to re-read it after every yield.
- Budget mapping: scripts are step 5 of the client frame, 0.30 ms of B1's 1 ms initially, with the whole
  scripting slice at 0.4 ms ([architecture.md](../architecture.md#one-client-frame)).
- Open question: where the `ClientApi` implementation lives — `sixm-client-core` (core, game-agnostic) or
  `sixm-client` (the DLL). [scripting.md](../scripting.md#32-outputs) names both `sixm-client-core` and
  `sixm-bot` as consumers of the generated traits, so the implementation in core with the spawn calls
  crossing into `sixm-gta6` through `sixm-game-api` is the reading here.
- The non-yielding `DeleteEntity` shares the ticket set with `CreatePed`; the plan puts it under
  `game.spawn` without saying whether it yields. Assumed synchronous here, flagged for the owner.
