# Milestones

Each issue is sized for one person plus AI in 1-3 days (S = 1 day, M = 2-3 days). Each issue below
links to its file in [issues/](issues/INDEX.md), cut from these titles and the work orders in the
subsystem documents. Owners as in [risks.md](risks.md).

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
  - [M0-001](issues/M0-001-logging-setup-sixm-common.md) Logging setup in `sixm-common` (tracing, file + console, non-blocking writer) (M)
  - [M0-002](issues/M0-002-config-loading-sixm-common.md) Config loading in `sixm-common` (TOML, documented defaults, env override) (M)
  - [M0-003](issues/M0-003-error-conventions.md) Error conventions: `error.rs` template and `thiserror`/`anyhow` lint guidance (S)
  - [M0-004](issues/M0-004-criterion-bench-harness-ci-baseline.md) Criterion bench harness and CI baseline comparison (M)
  - [M0-005](issues/M0-005-issue-and-adr-templates.md) Issue templates (feature, bug, spike) and ADR template (S)
  - [M0-006](issues/M0-006-windows-clippy-job.md) Windows clippy job for `x86_64-pc-windows-msvc` (S)
  - [M0-007](issues/M0-007-sixm-telemetry-skeleton.md) `sixm-telemetry` skeleton: Role, paths, Clock (S)
  - [M0-008](issues/M0-008-metrics-registry-and-export.md) Metrics registry, histograms, snapshot, log-line export (M)
  - [M0-009](issues/M0-009-log-rotation-and-retention.md) Log daily rotation, retention sweep, size safety net (S)
  - [M0-010](issues/M0-010-crash-record-and-panic-hook.md) Crash record and panic hook in `sixm-telemetry` (S)
  - [M0-011](issues/M0-011-supply-chain-cargo-deny-and-cargo-audit.md) Supply-chain checks: `cargo deny`, `cargo audit`, committed `Cargo.lock` (M)
  - [M0-012](issues/M0-012-governance-contributing-and-security-policy.md) Governance, contributing conduct, and security disclosure policy (M)

## M1 — Research spikes

All done before M2 code. Each spike produces throwaway code, a section in the named document and
an ADR update if a decision changes. Spike numbering is fixed (B §2).

- **Goal:** retire R1, R2, R3, R6, R7, R10, R11, R12 or change the plan.
- **Exit:** every spike has a written result answering the open questions it owns
  ([../bootstrap/answers-A.md](../bootstrap/answers-A.md)); ADR-0019 to ADR-0023 confirmed or amended.
- **Directions of the owner (2026-12-26)** for what only a run in the game can measure:
  - *Testers:* no computer with the game is at hand. Testers are looked for in public, with the
    [guide of the first test](../guide/test-in-game.md); nothing is published before the owner has read it.
  - *Layers (spikes 1 to 9, 12):* none comes first and none is recommended. Players take the one they
    want, so each supported layer gets the same checks.
  - *Crowd (spike 5):* 64 or more players around one player ([networking.md](networking.md) §8).
  - *Pages (spike 8):* four pages for everybody; the memory budget follows the measurement
    ([ADR-0015](decisions/0015-performance-budgets.md)).
  - *Single-player world (spike 14):* the streets stay empty, saves are blocked and backed up, and a story
    mission that starts is ended ([game-adapter.md](game-adapter.md) §14.1).
- **Depends on:** M0.
- **Issues:**
  - [M1-001](issues/M1-001-dll-loaded-by-larp-minidump.md) Spike 1: DLL loaded by larp, worker thread, log, minidump (M)
  - [M1-002](issues/M1-002-image-discovery-build-id-and-scan.md) Spike 2: image discovery, build id and native scan (M)
  - [M1-003](issues/M1-003-tick-carrier-and-election.md) Spike 3: tick carrier detour and script-thread election (M)
  - [M1-004](issues/M1-004-invoker-and-retc.md) Spike 4: call PLAYER_PED_ID, read position, retc (S)
  - [M1-005](issues/M1-005-spawn-and-delete-without-fibers.md) Spike 5: spawn and delete ped and vehicle without fibers (M)
  - [M1-006](issues/M1-006-outbound-quic-from-the-dll.md) Spike 6: outbound QUIC from the DLL under each layer (S)
  - [M1-007](issues/M1-007-present-hook-with-fg-backends.md) Spike 7: DXGI present hook with each FG backend (M)
  - [M1-008](issues/M1-008-cef-offscreen-shared-textures.md) Spike 8: CEF off-screen shared textures in the present hook (M)
  - [M1-009](issues/M1-009-input-hook-capture-and-release.md) Spike 9: input hook capture and release (M)
  - [M1-010](issues/M1-010-mlua-in-the-dll-with-d5-sandbox.md) Spike 10: mlua in the DLL with the D5 sandbox (M)
  - [M1-011](issues/M1-011-loader-differences-forks-and-victory.md) Spike 11: loader differences in larp forks and VIctory (M)
  - [M1-012](issues/M1-012-proton-spikes.md) Spike 12: spikes 1, 4, 6, 7 under larp Proton (M)
  - [M1-013](issues/M1-013-re-plan-after-spikes.md) Re-plan after spikes (M)
  - [M1-014](issues/M1-014-suppression-and-environment-natives-discovery.md) Spike 14: single-player suppression and environment natives (discovery) (M)

## M2 — Game API + GTA VI adapter (1.0.2.1)

- **Goal:** `sixm-game-api` implemented on 1.0.2.1 through `sixm-gta6`.
- **Exit:** in game, a debug command spawns, moves and deletes a ped and a vehicle and prints the
  local player state each frame, within B1; unknown build refused with a log line; unit tests on
  fake PE images pass; single-player state suppression (M1-014 discovery, M2-022 implementation)
  applies the measured slots, with unmeasured slots reporting unavailable rather than guessed.
- **Depends on:** M1 spikes 1-5, 9.
- **Issues:**
  - [M2-001](issues/M2-001-game-api-traits.md) `sixm-game-api` traits: Game, World, Entity, Ped, Vehicle, Player, Camera, Input, Tick, Frame (S)
  - [M2-002](issues/M2-002-build-data-loader-and-1021-file.md) Build data TOML schema, loader and the 1.0.2.1 file (S)
  - [M2-003](issues/M2-003-image-discovery-and-build-id.md) Image discovery and build id in `sixm-host` (M)
  - [M2-004](issues/M2-004-host-profiles-and-layer-data.md) Host profiles (larp, larp-amd, ReVictory) and layer data (M)
  - [M2-005](issues/M2-005-detour-module-rawdetour.md) Detour module in `sixm-host` on `retour::RawDetour` (S)
  - [M2-006](issues/M2-006-native-scan-pdata.md) Native scan over `.pdata` in `sixm-gta6` (M)
  - [M2-007](issues/M2-007-invoker-cells-and-typed-wrappers.md) Invoker: cells, native context, typed call wrappers (M)
  - [M2-008](issues/M2-008-memory-bounds-checked-reads.md) Memory module: bounds-checked reads (M)
  - [M2-009](issues/M2-009-tick-carrier-and-election.md) Tick carrier and script-thread election (M)
  - [M2-010](issues/M2-010-budgeted-native-batch.md) Time-budgeted native batch on the client tick (M)
  - [M2-011](issues/M2-011-read-local-player-state.md) Read local player state: position, heading, velocity, movement, animation, vehicle, seat (S)
  - [M2-012](issues/M2-012-ped-spawn-state-machine.md) Spawn state machine for peds, late-pin list, pin ledger (M)
  - [M2-013](issues/M2-013-move-delete-and-vehicle-seats.md) Delete and move remote entities; enter and leave vehicles (S)
  - [M2-014](issues/M2-014-input-hook-capture-release.md) Input hook: capture and release (S)
  - [M2-015](issues/M2-015-vectored-handler-minidump.md) Vectored exception handler with minidump (S)
  - [M2-016](issues/M2-016-xtask-build-diff.md) `xtask build-diff`: compare two build data files and report moved signatures (S)
  - [M2-017](issues/M2-017-dll-status-file-and-phases.md) DLL status file write and phases (M)
  - [M2-018](issues/M2-018-vehicle-spawn-and-model-keys.md) Vehicle spawn on the same machine, 64-bit model keys (S)
  - [M2-019](issues/M2-019-client-timing-brackets.md) Client timing brackets: `FrameCost` for the carrier and the present path (S)
  - [M2-020](issues/M2-020-notices-rows-ported-modules.md) Notices rows for every ported module (S)
  - [M2-021](issues/M2-021-m2-in-game-acceptance-run.md) M2 in-game acceptance run: debug command trigger and recorded result (S)
  - [M2-022](issues/M2-022-single-player-state-suppression.md) Single-player state suppression: ambient world, wanted level, story, autosave (M)
  - [M2-023](issues/M2-023-environment-natives-time-and-weather.md) Environment natives: set time of day and weather from the server (M)

## M3 — Network core

- **Goal:** clients and bots connect to a server that ticks.
- **Exit:** 8 `sixm-bot`s connect to `sixm-server` in dev auth mode, exchange reliable messages and
  datagrams for 10 minutes at 100 ms RTT; a 9th is rejected (developer mode cap); a client with a
  different protocol version is rejected with a clear message. `cargo xtask soak` is that run: it
  prints a table of the results, exits with 1 when one of them is not good enough, and leaves the
  logs, recordings and position logs in `target/soak`.
- **Depends on:** M1 spike 6 (client side only), M0.
- **Issues:** (detail in [networking.md](networking.md))
  - [M3-001](issues/M3-001-proto-version-limits-control-messages.md) `sixm-proto`: protocol version, limits and control messages (M)
  - [M3-002](issues/M3-002-proto-bitbuf-quantization.md) `sixm-proto`: bit writer/reader and quantization primitives (M)
  - [M3-003](issues/M3-003-net-transport-trait-quinn.md) `sixm-net`: transport trait and quinn implementation (M)
  - [M3-004](issues/M3-004-net-handshake-version-check-rejections.md) `sixm-net`: handshake, version check and every rejection path (M)
  - [M3-005](issues/M3-005-admission-dev-auth-cap.md) Admission, dev auth mode and the developer-mode 8-player cap (M)
  - [M3-006](issues/M3-006-server-fixed-tick-and-io-queues.md) `sixm-server`: fixed-tick simulation thread, I/O queues and tick metrics (M)
  - [M3-007](issues/M3-007-world-soa-entity-store.md) `sixm-world`: structure-of-arrays entity store with generational ids (M)
  - [M3-008](issues/M3-008-bot-fake-game.md) `sixm-bot`: fake game implementing `sixm-game-api` (M)
  - [M3-009](issues/M3-009-network-condition-simulation.md) Network condition simulation (latency, loss) (S)
  - [M3-010](issues/M3-010-security-skeleton-rate-limiter.md) `sixm-security` skeleton, documented limits and the rate limiter (M)
  - [M3-011](issues/M3-011-server-console-skeleton.md) Server console skeleton with the `metrics` verbs (S)
  - [M3-012](issues/M3-012-position-log-format-writer-reader.md) Position log format, writer, reader and `compare` (M)
  - [M3-013](issues/M3-013-security-keys-signatures-envelope.md) `sixm-security` keys, signatures and the token envelope (M)
  - [M3-014](issues/M3-014-netcode-record-format-writer-reader.md) Netcode record format, writer ring and reader (M)
  - [M3-015](issues/M3-015-common-ids-and-handle-table.md) `sixm-common` ids and the per-client entity handle table (S)
  - [M3-016](issues/M3-016-proto-ped-vehicle-records-update-echo.md) `sixm-proto`: ped and vehicle records, update and echo codecs (M)
  - [M3-017](issues/M3-017-security-event-schema-validation.md) `sixm-security`: declared net event schemas and payload validation (M)
  - [M3-018](issues/M3-018-net-certificate-pinning.md) `sixm-net` certificate pinning and trust-on-first-use (S)
  - [M3-019](issues/M3-019-security-token-ticket-certificate-formats.md) Session token, join ticket and license certificate formats (M)
  - [M3-020](issues/M3-020-replay-transport-virtual-clock.md) `ReplayTransport`, `VirtualClock` and the divergence report (M)
  - [M3-021](issues/M3-021-determinism-digest-and-lints.md) Determinism digest and `cargo xtask lints` (S)
  - [M3-022](issues/M3-022-bot-record-replay-drivers.md) `sixm-bot`: `--record`, `--replay` drivers and the `join_leave` scenario (M)
  - [M3-023](issues/M3-023-nonloopback-quic-check.md) Non-loopback QUIC check from a bot to a server (S)
  - [M3-024](issues/M3-024-m3-exit-test-8-bots-10-minutes.md) M3 exit test: 8 bots for 10 minutes at 100 ms RTT (S)

## M4 — Sync v1 = MVP

- **Goal:** the D1 MVP ([ADR-0001](decisions/0001-mvp-scope.md)).
- **Exit:** the D1 exit test passes and is recorded: 2 real clients + 6 bots, 30 min, 100 ms RTT,
  no crash, position error <= 0.5 m on foot and <= 2 m in vehicle, join/leave visible within 2 s,
  zero leaked spawn pins, B1 and B3 held; the D1 vehicles are server-created (M4-016: the shared
  and parked cars from `[[spawn]]` config, `EntitySpawned` before first snapshot).
- **Depends on:** M2, M3.
- **Issues:**
  - [M4-001](issues/M4-001-ped-vehicle-snapshot-encoding.md) Ped and vehicle snapshot encoding with quantization (M)
  - [M4-002](issues/M4-002-delta-compression-acked-baselines.md) Delta compression against acked baselines (M)
  - [M4-003](issues/M4-003-ownership-transfer-take-back.md) Ownership assignment, transfer and take-back (M)
  - [M4-004](issues/M4-004-server-validation.md) Server validation: speed, teleport, state changes (M)
  - [M4-005](issues/M4-005-interest-management-v1.md) Interest management v1 (nearest N per build) (M)
  - [M4-006](issues/M4-006-interpolation-remote-entity-driver.md) Interpolation buffer and remote entity driver (M)
  - [M4-007](issues/M4-007-join-leave-spawn-despawn.md) Join and leave: spawn and despawn remote players (M)
  - [M4-008](issues/M4-008-vehicle-seats-driver-passenger.md) Entering and leaving vehicles as driver and passenger (M)
  - [M4-009](issues/M4-009-position-log-wiring.md) Position log wiring and the D1 comparison (M)
  - [M4-010](issues/M4-010-bot-recording-and-replay.md) Netcode recording and replay in `sixm-bot` (S)
  - [M4-011](issues/M4-011-client-counters.md) Client-side counters: tick cost, RAM, bandwidth, entities (S)
  - [M4-012](issues/M4-012-d1-exit-test-and-recorded-run.md) D1 exit test script and recorded run (M)
  - [M4-013](issues/M4-013-world-columns-and-grid.md) `sixm-world`: replicated columns, `apply` and the spatial grid (M)
  - [M4-014](issues/M4-014-xtask-exit-test-cli.md) `cargo xtask exit-test`: CLI, table, JSON and exit codes (S)
  - [M4-015](issues/M4-015-client-frame-and-queues.md) Client frame, SPSC queues and echo reconciliation (M)
  - [M4-016](issues/M4-016-server-entity-creation-and-spawned-message.md) Server-authoritative entity creation and the EntitySpawned message (M)
  - [M4-017](issues/M4-017-environment-clock-and-weather-replication.md) Environment replication: server clock and weather to every client (S)
  - [M4-018](issues/M4-018-netcode-abuse-limits.md) Netcode abuse limits: floods, replay, direction and spam budgets (M)

## M5 — Launcher v1

- **Goal:** users install and connect without manual steps.
- **Exit:** on a clean Windows user account with larp installed, the launcher detects larp,
  installs `sixm-client.dll`, detects a stale copy in another mods folder, connects to a server by
  address, and exports logs and dumps as a zip.
- **Depends on:** M4 (a client worth installing), M1 spike 11.
- **Issues:** (detail in [launcher.md](launcher.md))
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  - [M5-001](issues/M5-001-launcher-app-skeleton-slint-shell.md) Launcher app skeleton and Slint shell (M)
  - [M5-002](issues/M5-002-layer-detection-fingerprint.md) Layer detection: fingerprint scoring and the ambiguity rule (M)
  - [M5-003](issues/M5-003-atomic-dll-install-update.md) Atomic DLL install, update and uninstall (M)
  - [M5-004](issues/M5-004-stale-dll-shadow-scan.md) Stale DLL detection across all mods folders (S)
  - [M5-005](issues/M5-005-signed-update-manifest-channels.md) Signed update manifest and channels (M)
  - [M5-006](issues/M5-006-direct-connect-launch-handoff.md) Direct connect and passing the target server to the client (M)
  - [M5-007](issues/M5-007-status-file-read-back.md) DLL status file read-back and the mismatch policy (M)
  - [M5-008](issues/M5-008-log-and-crash-dump-export.md) Log and crash-dump export (M)
  - [M5-009](issues/M5-009-setup-settings-connect-diagnostics-screens.md) Layer setup, Settings, Connect and Diagnostics screens (M)
  - [M5-010](issues/M5-010-sixm-layers-locate-launcher-fields.md) `sixm-layers` folder resolution and launcher-side layer fields (S)
  - [M5-011](issues/M5-011-launcher-config.md) Launcher config: struct and load/save in the app; migration and revalidation in `sixm-layers` (S)
  - [M5-012](issues/M5-012-update-download-staging.md) Update fetch, download, verification and staging (M)
  - [M5-013](issues/M5-013-launcher-self-update-helper.md) Launcher self-update through the `--apply-update` helper (M)
  - [M5-014](issues/M5-014-start-layer-and-watch.md) Start the layer and watch for the DLL to load (M)
  - [M5-015](issues/M5-015-process-probe-single-instance.md) Process probe, running-layer gate and launcher single instance (S)
  - [M5-016](issues/M5-016-sixm-uri-handler.md) Registered `sixm://` handler and single-instance forwarding (S)
  - [M5-017](issues/M5-017-version-summary-home.md) Version summary and mismatch matrix on Home (S)
  - [M5-018](issues/M5-018-m5-exit-test-end-to-end.md) M5 exit test: clean-account install, connect and export (M)
  - [M5-019](issues/M5-019-client-consumes-launch-file.md) Client consumes the launch file and connects (M)
  - [M5-020](issues/M5-020-release-pipeline-ci-signing-publishing.md) Release pipeline: build, sign, publish, runbook (M)
  - [M5-021](issues/M5-021-windows-code-signing-antivirus-reputation.md) Windows code signing, SmartScreen and antivirus false positives (S)

## M6 — Scripting v1

- **Goal:** FiveM-style resources on server and client.
- **Exit:** a sample resource with server and client scripts, net events with schemas, an export,
  a command, a state bag and a timer runs on server and in game; hot reload works; a schema
  violation and a CPU overrun are reported with `resource:file:line`; per-resource profiler output
  exported; client script cost within B1; client packages transfer at join, verify and cache
  (M6-027); the server-side per-resource KVP store works behind `kvp.read`/`kvp.write` (M6-028);
  player ACEs gate restricted commands (M6-029); the resource developer guide covers the above
  (M6-030).
- **Depends on:** M4, M1 spike 10.
- **Issues:** (detail in [scripting.md](scripting.md))
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  Former items 16 (headless tests) and 17 (DAP debugger) moved to M7-011 and Later (ADR-0018).
  M6-016 and M6-017 are an intentional gap: no issue files carry those numbers, by design, so that
  links written against the numbering stay stable.
  - [M6-001](issues/M6-001-wit-layout-and-first-interfaces.md) `wit/` layout and first interfaces (M)
  - [M6-002](issues/M6-002-xtask-codegen-pipeline-and-check.md) `xtask codegen`: parse, validate, emit traits, `--check` in CI (M)
  - [M6-003](issues/M6-003-resource-manifest-package-digest.md) `resource.toml` schema, package digest and path rules (M)
  - [M6-004](issues/M6-004-resource-lifecycle.md) Resource lifecycle: ensure, start, stop, restart, dependencies (M)
  - [M6-005](issues/M6-005-lua-sandbox-memory-cap-cpu-budget.md) Lua sandbox, memory cap and instruction budget (M)
  - [M6-006](issues/M6-006-coroutine-scheduler.md) Coroutine scheduler: `CreateThread`, `Wait`, timeouts (M)
  - [M6-007](issues/M6-007-net-events-schema-validation.md) Net events with schema validation and rate limits (M)
  - [M6-008](issues/M6-008-exports-and-commands.md) Exports and commands (M)
  - [M6-009](issues/M6-009-state-bags-and-routing-buckets.md) State bags and routing buckets (M)
  - [M6-010](issues/M6-010-convars-and-server-cfg.md) Convars and `server.cfg` (M)
  - [M6-011](issues/M6-011-client-scripting-host-dll.md) Client scripting host in the DLL (M)
  - [M6-012](issues/M6-012-error-reporting-and-dev-console.md) Error reporting with `resource:file:line`; in-game dev console (S)
  - [M6-013](issues/M6-013-per-resource-profiler.md) Per-resource profiler (M)
  - [M6-014](issues/M6-014-hot-reload-developer-mode.md) Hot reload in developer mode (S)
  - [M6-015](issues/M6-015-sixm-cli.md) `sixm` CLI: scaffold, dev server, lint, pack and sign (M)
  - [M6-018](issues/M6-018-fuzz-targets-host-functions.md) Fuzz targets for host functions and the loader (S)
  - [M6-019](issues/M6-019-security-capability-grants.md) `sixm-security::capability`: `Capability`, `CapabilitySet`, `grant`/`revoke` (M)
  - [M6-020](issues/M6-020-codegen-lua-glue-globals-stubs.md) Codegen: Lua glue, `globals.rs`, LuaLS stubs and API docs (M)
  - [M6-021](issues/M6-021-local-events-dispatch.md) Local events: `AddEventHandler`, `TriggerEvent`, per-handler isolation (S)
  - [M6-022](issues/M6-022-security-event-encode-rates.md) `sixm-security`: event payload encode and per-declared-event rate policies (S)
  - [M6-023](issues/M6-023-players-interface-names-ping-kick.md) `players` interface: list, names, ping, kick (S)
  - [M6-024](issues/M6-024-scriptbackend-seam-record-backend.md) `ScriptBackend` seam and the `RecordBackend` test (S)
  - [M6-025](issues/M6-025-exit-sample-resource-end-to-end.md) Exit: sample resource end to end, server and in game (M)
  - [M6-026](issues/M6-026-resource-signature-and-trust.md) `sixm-resources`: package signature and operator trust store (M)
  - [M6-027](issues/M6-027-resource-transfer-at-join-client-cache.md) Resource transfer at join: advertisement, fetch, verify and the client cache (M)
  - [M6-028](issues/M6-028-resource-kvp-store.md) Server-side per-resource KVP store (`SetResourceKvp` and friends) (M)
  - [M6-029](issues/M6-029-player-ace-permissions.md) Player permissions: minimal ACE model (`add_ace`, `IsPlayerAceAllowed`) (M)
  - [M6-030](issues/M6-030-resource-developer-guide.md) Resource developer guide (M)

## M7 — UI v1

- **Goal:** resource UI pages in game.
- **Exit:** a resource UI page shows in game, receives a message from a client script and posts a
  callback back; focus captures and releases input; CEF starts only when needed; CEF RAM within
  B4; present hook within B2 with FG on and off.
- **Depends on:** M6, M1 spikes 7-9.
- **Issues:** (detail in [ui.md](ui.md))
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  - [M7-001](issues/M7-001-sixm-ui-skeleton-and-trait.md) `sixm-ui` skeleton: config, page and frame types, `UiBackend` trait (S)
  - [M7-002](issues/M7-002-ui-helper-subprocess-and-cef-install.md) `sixm-ui-helper` subprocess and CEF install layout (M)
  - [M7-003](issues/M7-003-cef-accelerated-paint-shared-textures.md) `sixm-ui-cef`: accelerated paint and shared texture tokens (M)
  - [M7-004](issues/M7-004-resource-origins-and-file-serving.md) Per-resource origins and resource file serving (M)
  - [M7-005](issues/M7-005-compositor-in-the-present-hook.md) Compositor in the present hook (M)
  - [M7-006](issues/M7-006-focus-lease-and-input-routing.md) Focus lease and input routing (M)
  - [M7-007](issues/M7-007-lazy-start-draining-and-shutdown.md) Lazy start, draining and shutdown (M)
  - [M7-008](issues/M7-008-typed-ui-wit-declarations-and-stubs.md) Typed UI WIT declarations and generated stubs (M)
  - [M7-009](issues/M7-009-csp-navigation-and-scheme-allowlist.md) CSP, navigation and scheme allowlist (M)
  - [M7-010](issues/M7-010-ui-counters-and-d15-regression-gate.md) UI counters and the D15 regression gate (M)
  - [M7-011](issues/M7-011-headless-resource-tests-in-sixm-bot.md) Headless resource tests in `sixm-bot` (M)
  - [M7-012](issues/M7-012-host-page-and-per-resource-frames.md) Host page and per-resource frames (M)
  - [M7-013](issues/M7-013-present-detours-and-swap-chain-state.md) Present and `ResizeBuffers` detours, per-swap-chain state (M)
  - [M7-014](issues/M7-014-shared-texture-cache-open-fence-lru.md) Shared texture cache: open, fence and LRU (M)
  - [M7-015](issues/M7-015-bridge-envelope-limits-and-routing.md) Bridge envelope, limits and callback routing (M)
  - [M7-016](issues/M7-016-egui-dev-overlay-behind-dev-tools.md) egui dev overlay behind the `dev-tools` feature (S)
  - [M7-017](issues/M7-017-ui-exit-test-with-b2-and-b4.md) M7 exit test: UI page end to end with B2 and B4 recorded (S)

## M8 — Central services

- **Goal:** accounts and the server browser. There are no server licenses any more
  ([ADR-0041](decisions/0041-open-servers.md)), so the issues below that speak of them are history.
- **Exit:** a player registers, logs in from the launcher, sees a server in the browser and joins it with a join
  ticket; a server that nobody registered takes as many players as its operator says and is absent from the list; a
  server that is taken off the list disappears from the browser at once and goes on for who knows its address.
- **Depends on:** M3, M5.
- **Issues:** (detail in [services.md](services.md))
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  - [M8-001](issues/M8-001-sixm-services-skeleton-database-migrations.md) `sixm-services` skeleton, database and migrations (S)
  - [M8-002](issues/M8-002-account-registration-and-argon2id-credentials.md) Account registration, argon2id credentials and lockout (M)
  - [M8-003](issues/M8-003-session-tokens-and-refresh.md) Session tokens and refresh (M)
  - [M8-004](issues/M8-004-license-keys-issue-bind-revoke.md) License keys: issue, bind, revoke (M)
  - [M8-005](issues/M8-005-join-tickets-for-licensed-servers.md) Join tickets for licensed servers (S)
  - [M8-006](issues/M8-006-master-list-registration-and-heartbeat.md) Master list registration and heartbeat (M)
  - [M8-007](issues/M8-007-server-browser-screen-in-launcher.md) Server browser screen in the launcher (M)
  - [M8-008](issues/M8-008-launcher-login-flow.md) Launcher login flow (M)
  - [M8-009](issues/M8-009-rate-limits-and-abuse-controls.md) Rate limits and abuse controls (S)
  - [M8-010](issues/M8-010-heartbeat-load-test.md) Heartbeat load test (M)
  - [M8-011](issues/M8-011-mail-outbox-verification-and-password-reset.md) Mail outbox, verification and password reset (M)
  - [M8-012](issues/M8-012-license-file-and-server-identity.md) License file and server identity in `sixm-security` (S)
  - [M8-013](issues/M8-013-server-browser-api.md) Server browser API (S)
  - [M8-014](issues/M8-014-services-client-and-licensed-server-mode.md) Services client and licensed-mode wiring in `sixm-server` (M)
  - [M8-015](issues/M8-015-signing-key-rotation-and-overlap.md) Signing-key rotation and the overlap window (S)
  - [M8-016](issues/M8-016-retention-jobs.md) Retention jobs: IP truncation, purge, expired secrets (S)
  - [M8-017](issues/M8-017-launch-from-browser-row-with-ticket.md) Launch from a browser row with a join ticket (M)
  - [M8-018](issues/M8-018-release-key-chain-verification.md) Release-key revocation and expiry of the update manifest (S)
  - [M8-019](issues/M8-019-m8-exit-test.md) M8 exit test: register, browse, join, revoke (M)
  - [M8-020](issues/M8-020-per-server-ban-list.md) Per-server ban list (M)
  - [M8-021](issues/M8-021-diagnostics-report-upload.md) Diagnostics report upload endpoint (M)
  - [M8-022](issues/M8-022-services-operations-and-runbooks.md) Services operations: monitoring, backup/restore drill, runbooks (M)
  - [M8-023](issues/M8-023-listing-moderation-and-server-reports.md) Listing moderation: reserved names, report-a-server, takedown ladder (M)

## M9 — Scale

- **Goal:** the most players per process the hardware allows, measured and published.
- **Exit:** the step-up curve of [performance.md](performance.md) published next to
  [fivem-baseline.md](fivem-baseline.md); the top three costs profiled and fixed once.
- **Published:** [scaling.md](scaling.md), 1 024 players on an Apple M3.
- **Depends on:** M4, M6.
- **Issues:**
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  - [M9-001](issues/M9-001-spatial-index-for-interest-management.md) Spatial index for interest management (M)
  - [M9-002](issues/M9-002-bandwidth-budget-per-client.md) Bandwidth budget per client: accounting and ceiling enforcement (S)
  - [M9-003](issues/M9-003-step-up-load-test-driver.md) Step-up load test driver in `sixm-bot` (M)
  - [M9-004](issues/M9-004-server-per-tick-profiling-spans.md) Server per-tick profiling spans and report (M)
  - [M9-005](issues/M9-005-mimalloc-benchmark-and-decision.md) mimalloc benchmark and decision (S)
  - [M9-006](issues/M9-006-publish-the-scaling-curve.md) Publish the scaling curve (S)
  - [M9-007](issues/M9-007-fix-top-cost-1.md) Fix top cost #1 (M)
  - [M9-008](issues/M9-008-fix-top-cost-2.md) Fix top cost #2 (M)
  - [M9-009](issues/M9-009-fix-top-cost-3.md) Fix top cost #3 (M)
  - [M9-010](issues/M9-010-transport-decision-point.md) Transport decision point: keep `quinn` or replace it (S)
  - [M9-011](issues/M9-011-hot-path-allocations-and-ci-gates.md) Hot-path allocations: removal and CI regression gates (M)
  - [M9-012](issues/M9-012-multi-instance-trigger-check.md) Multi-instance services: trigger check against measured capacity (S)

## M10 — Platforms

- **Goal:** Linux server, Linux client through Proton, VIctory if spike 11 allows.
- **Exit:** a Linux server package runs the D1 scenario; the D1 exit test passes with one client on
  larp Proton (UI only if spike 12 allows); VIctory profile works or is documented as unsupported.
- **Depends on:** M5, M1 spikes 11 and 12.
- **Issues:**
  Provisional (`status/provisional`) until M1-013 re-plans them from the spike results.
  - [M10-001](issues/M10-001-linux-server-packaging.md) Linux server packaging (tarball, systemd unit) (M)
  - [M10-002](issues/M10-002-linux-launcher-larp-proton.md) Launcher on Linux: detect and start larp Proton (M)
  - [M10-003](issues/M10-003-proton-client-fixes.md) Client fixes under Proton from spike 12 (M)
  - [M10-004](issues/M10-004-victory-host-profile.md) VIctory host profile (if supported) (M)
  - [M10-005](issues/M10-005-d1-exit-test-linux-client.md) D1 exit test on Linux client (M)
  - [M10-006](issues/M10-006-sixm-uri-handler-linux.md) `sixm://` handler on Linux through an XDG desktop entry (S)
  - [M10-007](issues/M10-007-cef-under-proton-spike.md) Spike 12 extension: CEF under larp Proton (M)
  - [M10-008](issues/M10-008-launcher-packaging-linux.md) Launcher packaging and self-update on Linux (S)
  - [M10-009](issues/M10-009-linux-refresh-token-storage.md) Refresh-token storage on Linux (M)
  - [M10-010](issues/M10-010-services-production-packaging.md) Central services production packaging (M)
  - [M10-011](issues/M10-011-operator-guide.md) Operator guide: hosting a game server and the central services (S)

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
- L9 Combat sync (weapons, damage, death) ([ADR-0030](decisions/0030-no-combat-sync-v1.md))
- L10 HTTP from scripts behind a capability (no `http.request` capability in v1, request carried in ADR-0014)
- L11 Multi-instance central services: shared rate-limit store and listing/heartbeat sharding, entered only on an M9-012 trigger ([ADR-0035](decisions/0035-single-instance-services-v1.md))
- L12 Object/prop replication ([ADR-0031](decisions/0031-server-authoritative-entity-creation.md))
