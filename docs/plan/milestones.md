# Milestones

Each issue is sized for one person plus AI in 1-3 days (S = 1 day, M = 2-3 days). Session C writes
the issue files from the titles below and the work orders in the subsystem documents. Owners as in
[risks.md](risks.md).

```mermaid
flowchart LR
  M0 --> M1 --> M2 --> M4
  M1 --> M3 --> M4
  M4 --> M5
  M4 --> M6 --> M7
  M3 --> M8
  M5 --> M8
  M4 --> M9
  M6 --> M9
  M5 --> M10
  M1 --> M10
```

## M0 — Foundation

- **Goal:** a workspace every later issue can build on.
- **Exit:** CI green on Windows and Linux (fmt, clippy `-D warnings`, build, test, layering);
  `sixm-common` logging and config used by `sixm-server`; issue and ADR templates in the repo.
- **Depends on:** session A (done).
- **Issues:**
  1. Logging setup in `sixm-common` (tracing, file + console, non-blocking writer)
  2. Config loading in `sixm-common` (TOML, documented defaults, env override)
  3. Error conventions: `error.rs` template and `thiserror`/`anyhow` lint guidance
  4. Criterion bench harness and CI baseline comparison
  5. Issue templates (feature, bug, spike) and ADR template
  6. Windows clippy job for the `x86_64-pc-windows-msvc` target

## M1 — Research spikes

All done before M2 code. Each spike produces throwaway code, a section in the named document and
an ADR update if a decision changes. Spike numbering is fixed (B §2).

- **Goal:** retire R1, R2, R3, R6, R7, R10, R11, R12 or change the plan.
- **Exit:** every spike has a written result answering the open questions it owns
  ([../bootstrap/answers-A.md](../bootstrap/answers-A.md)); ADR-0019 to ADR-0023 confirmed or amended.
- **Depends on:** M0.
- **Issues:**
  1. Spike 1: Rust DLL loaded by larp from `%LOCALAPPDATA%\larp\mods`, worker thread, log, minidump on crash ([game-adapter.md](game-adapter.md), [observability.md](observability.md))
  2. Spike 2: discover the game image by CodeView record and compute the build id on larp, larp-amd, ReVictory; scan natives in Rust
  3. Spike 3: tick carrier detour with `retour::RawDetour`, script-thread election; count carrier calls per frame
  4. Spike 4: call `PLAYER_PED_ID` and read position; test `retc` and return cell counts
  5. Spike 5: spawn and delete a ped and a vehicle from the carrier without fibers; measure spawn latency, model loading, entity limits
  6. Spike 6: outbound QUIC from the DLL under larp, larp-amd, ReVictory
  7. Spike 7: DXGI present hook with each FG backend; one textured quad; PresentMon comparison
  8. Spike 8: CEF off-screen with shared textures composited in the present hook; frame cost and RAM (depends on spike 7)
  9. Spike 9: input hook: capture and release keyboard and mouse
  10. Spike 10: mlua in the DLL with the D5 sandbox, memory cap and instruction hook; cost per call
  11. Spike 11: loader differences in larp forks and released VIctory
  12. Spike 12: spikes 1, 4, 6, 7 under the larp Proton release

## M2 — Game API + GTA VI adapter (1.0.2.1)

- **Goal:** `sixm-game-api` implemented on 1.0.2.1 through `sixm-gta6`.
- **Exit:** in game, a debug command spawns, moves and deletes a ped and a vehicle and prints the
  local player state each frame, within B1; unknown build refused with a log line; unit tests on
  fake PE images pass.
- **Depends on:** M1 spikes 1-5, 9.
- **Issues:**
  1. `sixm-game-api` traits: Game, World, Entity, Ped, Vehicle, Player, Camera, Input, Tick, Frame
  2. Build data TOML schema, loader and 1.0.2.1 file
  3. Image discovery and build id in `sixm-host`
  4. Host profiles: larp, larp-amd, ReVictory
  5. Detour module in `sixm-host` on `retour::RawDetour`
  6. Native scan over `.pdata` in `sixm-gta6`
  7. Invoker: cells, native context, typed call wrappers
  8. Memory module: bounds-checked reads ([ADR-0020](decisions/0020-fault-policy.md))
  9. Tick carrier and script-thread election
  10. Time-budgeted native batch on the client tick
  11. Read local player state (position, heading, velocity, movement, animation, vehicle, seat)
  12. Spawn state machine for peds and vehicles, late-pin list and metric
  13. Delete and move remote entities; enter and leave vehicle as driver and passenger
  14. Input hook: capture and release
  15. Vectored exception handler with minidump
  16. `xtask build-diff`: compare two build data files and report moved signatures

## M3 — Network core

- **Goal:** clients and bots connect to a server that ticks.
- **Exit:** 8 `sixm-bot`s connect to `sixm-server` in dev auth mode, exchange reliable messages and
  datagrams for 10 minutes at 100 ms RTT; a 9th is rejected (developer mode cap); a client with a
  different protocol version is rejected with a clear message.
- **Depends on:** M1 spike 6 (client side only), M0.
- **Issues:** (detail in [networking.md](networking.md))
  1. `sixm-proto`: protocol version, control messages in pinned `bitcode`
  2. `sixm-proto`: bit writer/reader and quantization primitives
  3. `sixm-net`: transport trait and quinn implementation (datagrams + streams)
  4. `sixm-net`: handshake, version check, session lifecycle
  5. Dev auth mode and developer-mode cap in `sixm-server`
  6. `sixm-server`: fixed-tick simulation thread and I/O queues
  7. `sixm-world`: structure-of-arrays entity store with generational ids
  8. `sixm-bot`: fake game implementing `sixm-game-api`
  9. Network condition simulation (latency, loss) for tests
  10. `sixm-security`: rate limiter and message size limits
  11. Server console skeleton

## M4 — Sync v1 = MVP

- **Goal:** the D1 MVP ([ADR-0001](decisions/0001-mvp-scope.md)).
- **Exit:** the D1 exit test passes and is recorded: 2 real clients + 6 bots, 30 min, 100 ms RTT,
  no crash, position error <= 0.5 m on foot and <= 2 m in vehicle, join/leave visible within 2 s,
  zero leaked spawn pins, B1 and B3 held.
- **Depends on:** M2, M3.
- **Issues:**
  1. Ped and vehicle snapshot encoding with quantization
  2. Delta compression against acked baselines
  3. Ownership assignment, transfer and take-back
  4. Server validation: speed, teleport, state changes
  5. Interest management v1 (nearest N per build)
  6. Interpolation buffer and remote entity driver on the client
  7. Join and leave: spawn and despawn remote players
  8. Entering and leaving vehicles as driver and passenger
  9. Position log and the D1 comparison tool ([observability.md](observability.md))
  10. Netcode recording and replay in `sixm-bot`
  11. Client-side counters: tick cost, RAM, bandwidth, entities
  12. D1 exit test script and recorded run

## M5 — Launcher v1

- **Goal:** users install and connect without manual steps.
- **Exit:** on a clean Windows user account with larp installed, the launcher detects larp,
  installs `sixm-client.dll`, detects a stale copy in another mods folder, connects to a server by
  address, and exports logs and dumps as a zip.
- **Depends on:** M4 (a client worth installing), M1 spike 11.
- **Issues:** (detail in [launcher.md](launcher.md))
  1. Slint app skeleton and screens
  2. Layer detection (larp, larp-amd, ReVictory; VIctory reported unsupported)
  3. Atomic DLL install, update and uninstall
  4. Stale DLL detection across all mods folders
  5. Signed update manifest and channels
  6. Direct connect and passing the target server to the client
  7. DLL status file read-back
  8. Log and crash-dump export

## M6 — Scripting v1

- **Goal:** FiveM-style resources on server and client.
- **Exit:** a sample resource with server and client scripts, net events with schemas, an export,
  a command, a state bag and a timer runs on server and in game; hot reload works; a schema
  violation and a CPU overrun are reported with `resource:file:line`; per-resource profiler output
  exported; client script cost within B1.
- **Depends on:** M4, M1 spike 10.
- **Issues:** (detail in [scripting.md](scripting.md); debugger and headless tests may move to Later-in-v1)
  1. `wit/` layout and first interfaces
  2. `xtask codegen`: mlua glue, LuaLS stubs, docs, `--check`
  3. `resource.toml` schema and parser
  4. Resource lifecycle: ensure, start, stop, restart, dependencies
  5. Lua sandbox, memory cap, instruction budget
  6. Coroutine scheduler: `CreateThread`, `Wait`
  7. Net events with schema validation and rate limits
  8. Exports and commands
  9. State bags and routing buckets
  10. Convars and `server.cfg`
  11. Client scripting host in the DLL
  12. Error reporting with stack traces; in-game dev console
  13. Per-resource profiler
  14. Hot reload in developer mode
  15. `sixm` CLI: scaffold, dev server, lint, pack and sign
  16. Headless resource tests in `sixm-bot`
  17. DAP debugger
  18. Fuzz targets for host functions

## M7 — UI v1

- **Goal:** resource UI pages in game.
- **Exit:** a resource UI page shows in game, receives a message from a client script and posts a
  callback back; focus captures and releases input; CEF starts only when needed; CEF RAM within
  B4; present hook within B2 with FG on and off.
- **Depends on:** M6, M1 spikes 7-9.
- **Issues:** (detail in [ui.md](ui.md))
  1. `sixm-ui` trait and bridge message types
  2. `sixm-ui-helper` subprocess and CEF install layout
  3. `sixm-ui-cef`: browser, OSR with shared textures
  4. Per-resource frames and origins; resource file serving
  5. Compositor in the present hook
  6. Focus and input routing
  7. Lazy start and shutdown
  8. Script bridge: `SendNUIMessage` and `RegisterNUICallback` equivalents, typed
  9. CSP and navigation restrictions
  10. UI RAM and frame-cost counters

## M8 — Central services

- **Goal:** accounts, licensing and the server browser.
- **Exit:** a player registers, logs in from the launcher, sees a licensed server in the browser
  and joins it with a join ticket; an unlicensed server is capped at 8 and absent from the list; a
  revoked license delists within one heartbeat interval.
- **Depends on:** M3, M5.
- **Issues:** (detail in [services.md](services.md))
  1. `sixm-services` skeleton, database and migrations
  2. Account registration, email verification, login (argon2id)
  3. Session tokens and refresh
  4. License keys: issue, bind, revoke
  5. Join tickets for licensed servers
  6. Master list registration and heartbeat
  7. Server browser API and launcher screen
  8. Launcher login flow
  9. Rate limits and abuse controls
  10. Heartbeat load test

## M9 — Scale

- **Goal:** the most players per process the hardware allows, measured and published.
- **Exit:** the step-up curve of [performance.md](performance.md) published next to
  [fivem-baseline.md](fivem-baseline.md); the top three costs profiled and fixed once.
- **Depends on:** M4, M6.
- **Issues:**
  1. Spatial index for interest management
  2. Bandwidth budget enforcement per client
  3. Step-up load test driver in `sixm-bot`
  4. Server per-tick profiling spans and report
  5. mimalloc benchmark and decision
  6. Publish the scaling curve
  7. Fix top cost #1
  8. Fix top cost #2
  9. Fix top cost #3

## M10 — Platforms

- **Goal:** Linux server, Linux client through Proton, VIctory if spike 11 allows.
- **Exit:** a Linux server package runs the D1 scenario; the D1 exit test passes with one client on
  larp Proton (UI only if spike 12 allows); VIctory profile works or is documented as unsupported.
- **Depends on:** M5, M1 spikes 11 and 12.
- **Issues:**
  1. Linux server packaging (tarball, systemd unit)
  2. Launcher on Linux: detect and start larp Proton
  3. Client fixes under Proton from spike 12
  4. VIctory host profile (if supported)
  5. D1 exit test on Linux client

## Later (placeholders, no issues)

From [ADR-0014](decisions/0014-later-scope.md):

- L1 Custom content streaming
- L2 Voice chat
- L3 Anti-cheat
- L4 FiveM API compatibility shim
- L5 Discord and Steam login
- L6 wasmtime host and more languages
- L7 Native PC build adapter
- L8 One world across several processes
