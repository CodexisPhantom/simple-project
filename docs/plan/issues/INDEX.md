# Issue index

Generated in session C from the issue files in this folder. The files are the plan as it was
written: some of M5-M10 still say `status/provisional`, which ended with M1 on 2026-12-26 ([milestones.md](../milestones.md)).
Sizes: S = 1 day or less, M = 2-3 days (counted as 3 for critical paths). Owners follow
[risks.md](../risks.md): dev A game side, dev B server side.

| id | title | milestone | size | owner | depends on |
|---|---|---|---|---|---|
| [M0-001](M0-001-logging-setup-sixm-common.md) | Logging setup in `sixm-common` (tracing, file + console, non-blocking writer) | M0 | M | dev-b | M0-007 |
| [M0-002](M0-002-config-loading-sixm-common.md) | Config loading in `sixm-common` (TOML, documented defaults, env override) | M0 | M | dev-b | M0-007 |
| [M0-003](M0-003-error-conventions.md) | Error conventions: `error.rs` template and `thiserror`/`anyhow` lint guidance | M0 | S | dev-a | M0-007 |
| [M0-004](M0-004-criterion-bench-harness-ci-baseline.md) | Criterion bench harness and CI baseline comparison | M0 | M | dev-b | M0-001 |
| [M0-005](M0-005-issue-and-adr-templates.md) | Issue templates (feature, bug, spike) and ADR template | M0 | S | dev-a | none |
| [M0-006](M0-006-windows-clippy-job.md) | Windows clippy job for `x86_64-pc-windows-msvc` | M0 | S | dev-a | none |
| [M0-007](M0-007-sixm-telemetry-skeleton.md) | `sixm-telemetry` skeleton: Role, paths, Clock | M0 | S | dev-b | none |
| [M0-008](M0-008-metrics-registry-and-export.md) | Metrics registry, histograms, snapshot, log-line export | M0 | M | dev-b | M0-007 |
| [M0-009](M0-009-log-rotation-and-retention.md) | Log daily rotation, retention sweep, size safety net | M0 | S | dev-b | M0-001 |
| [M0-010](M0-010-crash-record-and-panic-hook.md) | Crash record and panic hook in `sixm-telemetry` | M0 | S | dev-a | M0-007 |
| [M0-011](M0-011-supply-chain-cargo-deny-and-cargo-audit.md) | Supply-chain checks: `cargo deny`, `cargo audit`, committed `Cargo.lock` | M0 | M | dev-b | M0-006 |
| [M0-012](M0-012-governance-contributing-and-security-policy.md) | Governance, contributing conduct, and security disclosure policy | M0 | M | dev-a, dev-b | M0-005 |
| [M1-001](M1-001-dll-loaded-by-larp-minidump.md) | Spike 1: DLL loaded by larp, worker thread, log, minidump | M1 | M | dev-a | M0-001, M0-010 |
| [M1-002](M1-002-image-discovery-build-id-and-scan.md) | Spike 2: image discovery, build id and native scan | M1 | M | dev-a | M1-001 |
| [M1-003](M1-003-tick-carrier-and-election.md) | Spike 3: tick carrier detour and script-thread election | M1 | M | dev-a | M1-001, M1-002 |
| [M1-004](M1-004-invoker-and-retc.md) | Spike 4: call PLAYER_PED_ID, read position, retc | M1 | S | dev-a | M1-001, M1-002 |
| [M1-005](M1-005-spawn-and-delete-without-fibers.md) | Spike 5: spawn and delete ped and vehicle without fibers | M1 | M | dev-a | M1-004 |
| [M1-006](M1-006-outbound-quic-from-the-dll.md) | Spike 6: outbound QUIC from the DLL under each layer | M1 | S | dev-b | M1-001 |
| [M1-007](M1-007-present-hook-with-fg-backends.md) | Spike 7: DXGI present hook with each FG backend | M1 | M | dev-a | M1-001 |
| [M1-008](M1-008-cef-offscreen-shared-textures.md) | Spike 8: CEF off-screen shared textures in the present hook | M1 | M | dev-a | M1-007 |
| [M1-009](M1-009-input-hook-capture-and-release.md) | Spike 9: input hook capture and release | M1 | M | dev-a | M1-001 |
| [M1-010](M1-010-mlua-in-the-dll-with-d5-sandbox.md) | Spike 10: mlua in the DLL with the D5 sandbox | M1 | M | dev-b | M1-003 |
| [M1-011](M1-011-loader-differences-forks-and-victory.md) | Spike 11: loader differences in larp forks and VIctory | M1 | M | dev-a | M1-001 |
| [M1-012](M1-012-proton-spikes.md) | Spike 12: spikes 1, 4, 6, 7 under larp Proton | M1 | M | dev-a | M1-001, M1-004, M1-006, M1-007, M1-008 |
| [M1-013](M1-013-re-plan-after-spikes.md) | Re-plan after spikes | M1 | M | dev-a, dev-b | M1-001, M1-002, M1-003, M1-004, M1-005, M1-006, M1-007, M1-008, M1-009, M1-010, M1-011, M1-012 |
| [M1-014](M1-014-suppression-and-environment-natives-discovery.md) | Spike 14: single-player suppression and environment natives (discovery) | M1 | M | dev-a | M1-004 |
| [M2-001](M2-001-game-api-traits.md) | `sixm-game-api` traits: Game, World, Entity, Ped, Vehicle, Player, Camera, Input, Tick, Frame | M2 | S | dev-a | M0-003 |
| [M2-002](M2-002-build-data-loader-and-1021-file.md) | Build data TOML schema, loader and the 1.0.2.1 file | M2 | S | dev-a | M1-002, M0-002 |
| [M2-003](M2-003-image-discovery-and-build-id.md) | Image discovery and build id in `sixm-host` | M2 | M | dev-a | M1-001, M1-002, M0-001 |
| [M2-004](M2-004-host-profiles-and-layer-data.md) | Host profiles (larp, larp-amd, ReVictory) and layer data | M2 | M | dev-a | M1-001, M0-002 |
| [M2-005](M2-005-detour-module-rawdetour.md) | Detour module in `sixm-host` on `retour::RawDetour` | M2 | S | dev-a | M1-001, M1-003 |
| [M2-006](M2-006-native-scan-pdata.md) | Native scan over `.pdata` in `sixm-gta6` | M2 | M | dev-a | M1-002, M1-004 |
| [M2-007](M2-007-invoker-cells-and-typed-wrappers.md) | Invoker: cells, native context, typed call wrappers | M2 | M | dev-a | M1-004, M2-002, M2-006, M0-004 |
| [M2-008](M2-008-memory-bounds-checked-reads.md) | Memory module: bounds-checked reads | M2 | M | dev-a | M1-002, M1-004 |
| [M2-009](M2-009-tick-carrier-and-election.md) | Tick carrier and script-thread election | M2 | M | dev-a | M1-003, M1-004, M2-005, M2-006, M0-001 |
| [M2-010](M2-010-budgeted-native-batch.md) | Time-budgeted native batch on the client tick | M2 | M | dev-a | M2-009, M2-007, M1-003, M1-004 |
| [M2-011](M2-011-read-local-player-state.md) | Read local player state: position, heading, velocity, movement, animation, vehicle, seat | M2 | S | dev-a | M1-004, M2-007, M2-002 |
| [M2-012](M2-012-ped-spawn-state-machine.md) | Spawn state machine for peds, late-pin list, pin ledger | M2 | M | dev-a | M1-005, M2-007, M2-008, M2-002, M0-008 |
| [M2-013](M2-013-move-delete-and-vehicle-seats.md) | Delete and move remote entities; enter and leave vehicles | M2 | S | dev-a | M2-012, M2-011 |
| [M2-014](M2-014-input-hook-capture-release.md) | Input hook: capture and release | M2 | S | dev-a | M1-009, M2-005, M2-001 |
| [M2-015](M2-015-vectored-handler-minidump.md) | Vectored exception handler with minidump | M2 | S | dev-a | M1-001, M0-010, M0-007 |
| [M2-016](M2-016-xtask-build-diff.md) | `xtask build-diff`: compare two build data files and report moved signatures | M2 | S | dev-a | M2-002, M2-006 |
| [M2-017](M2-017-dll-status-file-and-phases.md) | DLL status file write and phases | M2 | M | dev-a | M0-007, M1-001, M2-003 |
| [M2-018](M2-018-vehicle-spawn-and-model-keys.md) | Vehicle spawn on the same machine, 64-bit model keys | M2 | S | dev-a | M2-012, M1-005, M2-002 |
| [M2-019](M2-019-client-timing-brackets.md) | Client timing brackets: `FrameCost` for the carrier and the present path | M2 | S | dev-a | M0-008, M1-003, M2-009 |
| [M2-020](M2-020-notices-rows-ported-modules.md) | Notices rows for every ported module | M2 | S | dev-a | M2-003, M2-006, M2-007, M2-009, M2-012 |
| [M2-021](M2-021-m2-in-game-acceptance-run.md) | M2 in-game acceptance run: debug command trigger and recorded result | M2 | S | dev-a | M2-011, M2-012, M2-013, M2-017, M2-018 |
| [M2-022](M2-022-single-player-state-suppression.md) | Single-player state suppression: ambient world, wanted level, story, autosave | M2 | M | dev-a | M1-014, M2-002, M2-007, M2-009 |
| [M2-023](M2-023-environment-natives-time-and-weather.md) | Environment natives: set time of day and weather from the server | M2 | M | dev-a | M1-014, M2-002, M2-007, M2-009 |
| [M3-001](M3-001-proto-version-limits-control-messages.md) | `sixm-proto`: protocol version, limits and control messages | M3 | M | dev-b | M0-003 |
| [M3-002](M3-002-proto-bitbuf-quantization.md) | `sixm-proto`: bit writer/reader and quantization primitives | M3 | M | dev-b | M0-004, M3-001 |
| [M3-003](M3-003-net-transport-trait-quinn.md) | `sixm-net`: transport trait and quinn implementation | M3 | M | dev-b | M0-004, M3-001 |
| [M3-004](M3-004-net-handshake-version-check-rejections.md) | `sixm-net`: handshake, version check and every rejection path | M3 | M | dev-b | M3-001, M3-003, M3-005 |
| [M3-005](M3-005-admission-dev-auth-cap.md) | Admission, dev auth mode and the developer-mode 8-player cap | M3 | M | dev-b | M3-001, M3-010 |
| [M3-006](M3-006-server-fixed-tick-and-io-queues.md) | `sixm-server`: fixed-tick simulation thread, I/O queues and tick metrics | M3 | M | dev-b | M3-003, M3-004, M3-007, M0-007, M0-008 |
| [M3-007](M3-007-world-soa-entity-store.md) | `sixm-world`: structure-of-arrays entity store with generational ids | M3 | M | dev-b | M3-015, M0-004 |
| [M3-008](M3-008-bot-fake-game.md) | `sixm-bot`: fake game implementing `sixm-game-api` | M3 | M | dev-a | M2-001, M3-004, M3-012 |
| [M3-009](M3-009-network-condition-simulation.md) | Network condition simulation (latency, loss) | M3 | S | dev-b | M3-003, M3-008 |
| [M3-010](M3-010-security-skeleton-rate-limiter.md) | `sixm-security` skeleton, documented limits and the rate limiter | M3 | M | dev-b | M0-002, M0-003, M0-004 |
| [M3-011](M3-011-server-console-skeleton.md) | Server console skeleton with the `metrics` verbs | M3 | S | dev-b | M0-008, M3-006 |
| [M3-012](M3-012-position-log-format-writer-reader.md) | Position log format, writer, reader and `compare` | M3 | M | dev-b | M0-007, M3-001, M3-015 |
| [M3-013](M3-013-security-keys-signatures-envelope.md) | `sixm-security` keys, signatures and the token envelope | M3 | M | dev-b | M3-010 |
| [M3-014](M3-014-netcode-record-format-writer-reader.md) | Netcode record format, writer ring and reader | M3 | M | dev-b | M3-001, M3-003, M0-007 |
| [M3-015](M3-015-common-ids-and-handle-table.md) | `sixm-common` ids and the per-client entity handle table | M3 | S | dev-b | M0-003 |
| [M3-016](M3-016-proto-ped-vehicle-records-update-echo.md) | `sixm-proto`: ped and vehicle records, update and echo codecs | M3 | M | dev-b | M3-001, M3-002, M3-015, M0-004 |
| [M3-017](M3-017-security-event-schema-validation.md) | `sixm-security`: declared net event schemas and payload validation | M3 | M | dev-b | M3-001, M3-010 |
| [M3-018](M3-018-net-certificate-pinning.md) | `sixm-net` certificate pinning and trust-on-first-use | M3 | S | dev-b | M3-003, M3-013 |
| [M3-019](M3-019-security-token-ticket-certificate-formats.md) | Session token, join ticket and license certificate formats | M3 | M | dev-b | M3-013 |
| [M3-020](M3-020-replay-transport-virtual-clock.md) | `ReplayTransport`, `VirtualClock` and the divergence report | M3 | M | dev-b | M3-014, M3-003, M0-007 |
| [M3-021](M3-021-determinism-digest-and-lints.md) | Determinism digest and `cargo xtask lints` | M3 | S | dev-b | M3-020, M0-007 |
| [M3-022](M3-022-bot-record-replay-drivers.md) | `sixm-bot`: `--record`, `--replay` drivers and the `join_leave` scenario | M3 | M | dev-b | M3-008, M3-014, M3-020, M3-021 |
| [M3-023](M3-023-nonloopback-quic-check.md) | Non-loopback QUIC check from a bot to a server | M3 | S | dev-b | M1-006, M3-003, M3-008 |
| [M3-024](M3-024-m3-exit-test-8-bots-10-minutes.md) | M3 exit test: 8 bots for 10 minutes at 100 ms RTT | M3 | S | dev-b | M3-004, M3-005, M3-006, M3-007, M3-008, M3-009, M3-010, M3-011, M3-016 |
| [M4-001](M4-001-ped-vehicle-snapshot-encoding.md) | Ped and vehicle snapshot encoding with quantization | M4 | M | dev-b | M3-002, M3-007, M3-016, M4-013 |
| [M4-002](M4-002-delta-compression-acked-baselines.md) | Delta compression against acked baselines | M4 | M | dev-b | M4-001, M3-001, M3-002 |
| [M4-003](M4-003-ownership-transfer-take-back.md) | Ownership assignment, transfer and take-back | M4 | M | dev-b | M3-001, M3-007, M4-013 |
| [M4-004](M4-004-server-validation.md) | Server validation: speed, teleport, state changes | M4 | M | dev-b | M3-007, M4-003 |
| [M4-005](M4-005-interest-management-v1.md) | Interest management v1 (nearest N per build) | M4 | M | dev-b | M1-005, M3-001, M3-007, M4-013 |
| [M4-006](M4-006-interpolation-remote-entity-driver.md) | Interpolation buffer and remote entity driver | M4 | M | dev-a | M3-002, M4-001, M2-013 |
| [M4-007](M4-007-join-leave-spawn-despawn.md) | Join and leave: spawn and despawn remote players | M4 | M | dev-a | M1-005, M2-012, M3-004, M4-001, M4-006 |
| [M4-008](M4-008-vehicle-seats-driver-passenger.md) | Entering and leaving vehicles as driver and passenger | M4 | M | dev-a | M2-013, M4-003, M4-007 |
| [M4-009](M4-009-position-log-wiring.md) | Position log wiring and the D1 comparison | M4 | M | dev-b | M3-012, M4-006, M4-007 |
| [M4-010](M4-010-bot-recording-and-replay.md) | Netcode recording and replay in `sixm-bot` | M4 | S | dev-b | M3-008, M3-014, M4-007, M4-008 |
| [M4-011](M4-011-client-counters.md) | Client-side counters: tick cost, RAM, bandwidth, entities | M4 | S | dev-a | M0-008, M4-006, M4-007 |
| [M4-012](M4-012-d1-exit-test-and-recorded-run.md) | D1 exit test script and recorded run | M4 | M | dev-a, dev-b | M4-001, M4-002, M4-003, M4-004, M4-005, M4-006, M4-007, M4-008, M4-009, M4-010, M4-011, M4-013, M4-014, M4-015 |
| [M4-013](M4-013-world-columns-and-grid.md) | `sixm-world`: replicated columns, `apply` and the spatial grid | M4 | M | dev-b | M3-007 |
| [M4-014](M4-014-xtask-exit-test-cli.md) | `cargo xtask exit-test`: CLI, table, JSON and exit codes | M4 | S | dev-b | M4-009 |
| [M4-015](M4-015-client-frame-and-queues.md) | Client frame, SPSC queues and echo reconciliation | M4 | M | dev-a | M4-006, M4-007, M3-001 |
| [M4-016](M4-016-server-entity-creation-and-spawned-message.md) | Server-authoritative entity creation and the EntitySpawned message | M4 | M | dev-b | M3-001, M3-007, M4-005, M4-013 |
| [M4-017](M4-017-environment-clock-and-weather-replication.md) | Environment replication: server clock and weather to every client | M4 | S | dev-b | M3-001, M2-023, M4-007 |
| [M4-018](M4-018-netcode-abuse-limits.md) | Netcode abuse limits: floods, replay, direction and spam budgets | M4 | M | dev-b | M3-003, M3-004, M4-003, M4-004 |
| [M5-001](M5-001-launcher-app-skeleton-slint-shell.md) | Launcher app skeleton and Slint shell | M5 | M | dev-a | none |
| [M5-002](M5-002-layer-detection-fingerprint.md) | Layer detection: fingerprint scoring and the ambiguity rule | M5 | M | dev-a | M1-011, M5-010 |
| [M5-003](M5-003-atomic-dll-install-update.md) | Atomic DLL install, update and uninstall | M5 | M | dev-a | M5-010, M5-015 |
| [M5-004](M5-004-stale-dll-shadow-scan.md) | Stale DLL detection across all mods folders | M5 | S | dev-a | M5-003, M5-010 |
| [M5-005](M5-005-signed-update-manifest-channels.md) | Signed update manifest and channels | M5 | M | dev-a | M3-013, M5-010 |
| [M5-006](M5-006-direct-connect-launch-handoff.md) | Direct connect and passing the target server to the client | M5 | M | dev-a | M3-001, M5-010 |
| [M5-007](M5-007-status-file-read-back.md) | DLL status file read-back and the mismatch policy | M5 | M | dev-a | M2-017, M5-003, M5-006 |
| [M5-008](M5-008-log-and-crash-dump-export.md) | Log and crash-dump export | M5 | M | dev-a | M0-001, M0-007, M2-017, M5-010 |
| [M5-009](M5-009-setup-settings-connect-diagnostics-screens.md) | Layer setup, Settings, Connect and Diagnostics screens | M5 | M | dev-a | M5-001, M5-002, M5-004, M5-006, M5-007, M5-008, M5-011 |
| [M5-010](M5-010-sixm-layers-locate-launcher-fields.md) | `sixm-layers` folder resolution and launcher-side layer fields | M5 | S | dev-a | M2-004 |
| [M5-011](M5-011-launcher-config.md) | Launcher config: struct and load/save in the app; migration and revalidation in `sixm-layers` | M5 | S | dev-a | M5-002, M5-010 |
| [M5-012](M5-012-update-download-staging.md) | Update fetch, download, verification and staging | M5 | M | dev-a | M5-003, M5-005 |
| [M5-013](M5-013-launcher-self-update-helper.md) | Launcher self-update through the `--apply-update` helper | M5 | M | dev-a | M5-001, M5-005, M5-012 |
| [M5-014](M5-014-start-layer-and-watch.md) | Start the layer and watch for the DLL to load | M5 | M | dev-a | M1-011, M5-006, M5-010, M5-015 |
| [M5-015](M5-015-process-probe-single-instance.md) | Process probe, running-layer gate and launcher single instance | M5 | S | dev-a | M5-010 |
| [M5-016](M5-016-sixm-uri-handler.md) | Registered `sixm://` handler and single-instance forwarding | M5 | S | dev-a | M5-001, M5-006, M5-015 |
| [M5-017](M5-017-version-summary-home.md) | Version summary and mismatch matrix on Home | M5 | S | dev-a | M5-001, M5-005, M5-007 |
| [M5-018](M5-018-m5-exit-test-end-to-end.md) | M5 exit test: clean-account install, connect and export | M5 | M | dev-a | M4-012, M5-001, M5-002, M5-003, M5-004, M5-005, M5-006, M5-007, M5-008, M5-009, M5-011, M5-012, M5-014, M5-016, M5-017, M5-019 |
| [M5-019](M5-019-client-consumes-launch-file.md) | Client consumes the launch file and connects | M5 | M | dev-a | M5-006, M2-017, M4-007 |
| [M5-020](M5-020-release-pipeline-ci-signing-publishing.md) | Release pipeline: build, sign, publish, runbook | M5 | M | dev-a | M5-005, M5-012, M5-013 |
| [M5-021](M5-021-windows-code-signing-antivirus-reputation.md) | Windows code signing, SmartScreen and antivirus false positives | M5 | S | dev-a | M5-020 |
| [M6-001](M6-001-wit-layout-and-first-interfaces.md) | `wit/` layout and first interfaces | M6 | M | dev-b | none |
| [M6-002](M6-002-xtask-codegen-pipeline-and-check.md) | `xtask codegen`: parse, validate, emit traits, `--check` in CI | M6 | M | dev-b | M6-001 |
| [M6-003](M6-003-resource-manifest-package-digest.md) | `resource.toml` schema, package digest and path rules | M6 | M | dev-b | M6-001 |
| [M6-004](M6-004-resource-lifecycle.md) | Resource lifecycle: ensure, start, stop, restart, dependencies | M6 | M | dev-b | M6-003, M6-020, M6-008 |
| [M6-005](M6-005-lua-sandbox-memory-cap-cpu-budget.md) | Lua sandbox, memory cap and instruction budget | M6 | M | dev-b | M6-001, M1-010, M0-004 |
| [M6-006](M6-006-coroutine-scheduler.md) | Coroutine scheduler: `CreateThread`, `Wait`, timeouts | M6 | M | dev-b | M6-020 |
| [M6-007](M6-007-net-events-schema-validation.md) | Net events with schema validation and rate limits | M6 | M | dev-b | M6-021, M6-022, M3-003 |
| [M6-008](M6-008-exports-and-commands.md) | Exports and commands | M6 | M | dev-b | M6-021 |
| [M6-009](M6-009-state-bags-and-routing-buckets.md) | State bags and routing buckets | M6 | M | dev-b | M6-004, M4-005 |
| [M6-010](M6-010-convars-and-server-cfg.md) | Convars and `server.cfg` | M6 | M | dev-b | M6-019, M6-003 |
| [M6-011](M6-011-client-scripting-host-dll.md) | Client scripting host in the DLL | M6 | M | dev-a | M6-020, M2-001, M2-009, M2-012, M1-003, M1-005, M1-010 |
| [M6-012](M6-012-error-reporting-and-dev-console.md) | Error reporting with `resource:file:line`; in-game dev console | M6 | S | dev-b | M6-005 |
| [M6-013](M6-013-per-resource-profiler.md) | Per-resource profiler | M6 | M | dev-b | M6-004, M6-009 |
| [M6-014](M6-014-hot-reload-developer-mode.md) | Hot reload in developer mode | M6 | S | dev-b | M6-004 |
| [M6-015](M6-015-sixm-cli.md) | `sixm` CLI: scaffold, dev server, lint, pack and sign | M6 | M | dev-b | M6-003, M6-004, M6-026 |
| [M6-018](M6-018-fuzz-targets-host-functions.md) | Fuzz targets for host functions and the loader | M6 | S | dev-b | M6-005, M6-020, M6-022 |
| [M6-019](M6-019-security-capability-grants.md) | `sixm-security::capability`: `Capability`, `CapabilitySet`, `grant`/`revoke` | M6 | M | dev-b | M6-002 |
| [M6-020](M6-020-codegen-lua-glue-globals-stubs.md) | Codegen: Lua glue, `globals.rs`, LuaLS stubs and API docs | M6 | M | dev-b | M6-002, M6-005 |
| [M6-021](M6-021-local-events-dispatch.md) | Local events: `AddEventHandler`, `TriggerEvent`, per-handler isolation | M6 | S | dev-b | M6-006 |
| [M6-022](M6-022-security-event-encode-rates.md) | `sixm-security`: event payload encode and per-declared-event rate policies | M6 | S | dev-b | M3-010, M6-019 |
| [M6-023](M6-023-players-interface-names-ping-kick.md) | `players` interface: list, names, ping, kick | M6 | S | dev-b | M6-019, M6-020 |
| [M6-024](M6-024-scriptbackend-seam-record-backend.md) | `ScriptBackend` seam and the `RecordBackend` test | M6 | S | dev-b | M6-004 |
| [M6-025](M6-025-exit-sample-resource-end-to-end.md) | Exit: sample resource end to end, server and in game | M6 | M | dev-b | M6-007, M6-008, M6-009, M6-010, M6-011, M6-012, M6-013, M6-014 |
| [M6-026](M6-026-resource-signature-and-trust.md) | `sixm-resources`: package signature and operator trust store | M6 | M | dev-b | M6-003, M3-013 |
| [M6-027](M6-027-resource-transfer-at-join-client-cache.md) | Resource transfer at join: advertisement, fetch, verify and the client cache | M6 | M | dev-b | M6-003, M6-026, M3-003 |
| [M6-028](M6-028-resource-kvp-store.md) | Server-side per-resource KVP store (`SetResourceKvp` and friends) | M6 | M | dev-b | M6-001, M6-019, M6-020, M6-004 |
| [M6-029](M6-029-player-ace-permissions.md) | Player permissions: minimal ACE model (`add_ace`, `IsPlayerAceAllowed`) | M6 | M | dev-b | M6-019, M6-010, M6-008 |
| [M6-030](M6-030-resource-developer-guide.md) | Resource developer guide | M6 | M | dev-b | M6-015, M6-020, M6-026, M6-027, M6-028, M6-029 |
| [M7-001](M7-001-sixm-ui-skeleton-and-trait.md) | `sixm-ui` skeleton: config, page and frame types, `UiBackend` trait | M7 | S | dev-a | M0-002 |
| [M7-002](M7-002-ui-helper-subprocess-and-cef-install.md) | `sixm-ui-helper` subprocess and CEF install layout | M7 | M | dev-a | M1-008, M0-001, M7-001 |
| [M7-003](M7-003-cef-accelerated-paint-shared-textures.md) | `sixm-ui-cef`: accelerated paint and shared texture tokens | M7 | M | dev-a | M1-008, M7-002, M7-012 |
| [M7-004](M7-004-resource-origins-and-file-serving.md) | Per-resource origins and resource file serving | M7 | M | dev-a | M1-008, M7-002 |
| [M7-005](M7-005-compositor-in-the-present-hook.md) | Compositor in the present hook | M7 | M | dev-a | M1-007, M2-005, M7-003, M7-012, M7-013 |
| [M7-006](M7-006-focus-lease-and-input-routing.md) | Focus lease and input routing | M7 | M | dev-a | M1-009, M2-014, M7-001, M7-012 |
| [M7-007](M7-007-lazy-start-draining-and-shutdown.md) | Lazy start, draining and shutdown | M7 | M | dev-a | M6-011, M7-001, M7-002 |
| [M7-008](M7-008-typed-ui-wit-declarations-and-stubs.md) | Typed UI WIT declarations and generated stubs | M7 | M | dev-a | M6-002, M6-011, M7-001 |
| [M7-009](M7-009-csp-navigation-and-scheme-allowlist.md) | CSP, navigation and scheme allowlist | M7 | M | dev-a | M1-008, M7-004, M7-012 |
| [M7-010](M7-010-ui-counters-and-d15-regression-gate.md) | UI counters and the D15 regression gate | M7 | M | dev-a | M0-004, M0-008, M7-003, M7-005, M7-013 |
| [M7-011](M7-011-headless-resource-tests-in-sixm-bot.md) | Headless resource tests in `sixm-bot` | M7 | M | dev-b | M3-008, M6-011, M6-015 |
| [M7-012](M7-012-host-page-and-per-resource-frames.md) | Host page and per-resource frames | M7 | M | dev-a | M1-008, M7-002, M7-004 |
| [M7-013](M7-013-present-detours-and-swap-chain-state.md) | Present and `ResizeBuffers` detours, per-swap-chain state | M7 | M | dev-a | M1-007, M2-005 |
| [M7-014](M7-014-shared-texture-cache-open-fence-lru.md) | Shared texture cache: open, fence and LRU | M7 | M | dev-a | M1-008, M7-003, M7-013 |
| [M7-015](M7-015-bridge-envelope-limits-and-routing.md) | Bridge envelope, limits and callback routing | M7 | M | dev-a | M7-001, M6-011 |
| [M7-016](M7-016-egui-dev-overlay-behind-dev-tools.md) | egui dev overlay behind the `dev-tools` feature | M7 | S | dev-a | M7-005 |
| [M7-017](M7-017-ui-exit-test-with-b2-and-b4.md) | M7 exit test: UI page end to end with B2 and B4 recorded | M7 | S | dev-a | M7-003, M7-004, M7-005, M7-006, M7-007, M7-008, M7-010, M7-012, M7-015 |
| [M8-001](M8-001-sixm-services-skeleton-database-migrations.md) | `sixm-services` skeleton, database and migrations | M8 | S | dev-b | M0-001, M0-002, M0-007 |
| [M8-002](M8-002-account-registration-and-argon2id-credentials.md) | Account registration, argon2id credentials and lockout | M8 | M | dev-b | M8-001 |
| [M8-003](M8-003-session-tokens-and-refresh.md) | Session tokens and refresh | M8 | M | dev-b | M8-002, M3-013 |
| [M8-004](M8-004-license-keys-issue-bind-revoke.md) | License keys: issue, bind, revoke | M8 | M | dev-b | M8-001, M8-012, M3-013 |
| [M8-005](M8-005-join-tickets-for-licensed-servers.md) | Join tickets for licensed servers | M8 | S | dev-b | M8-003, M8-004, M3-013 |
| [M8-006](M8-006-master-list-registration-and-heartbeat.md) | Master list registration and heartbeat | M8 | M | dev-b | M8-004, M3-013 |
| [M8-007](M8-007-server-browser-screen-in-launcher.md) | Server browser screen in the launcher | M8 | M | dev-a | M5-001, M8-013, M8-014 |
| [M8-008](M8-008-launcher-login-flow.md) | Launcher login flow | M8 | M | dev-a | M5-001, M8-003, M8-014 |
| [M8-009](M8-009-rate-limits-and-abuse-controls.md) | Rate limits and abuse controls | M8 | S | dev-b | M3-010, M8-003, M8-006 |
| [M8-010](M8-010-heartbeat-load-test.md) | Heartbeat load test | M8 | M | dev-b | M3-008, M8-006 |
| [M8-011](M8-011-mail-outbox-verification-and-password-reset.md) | Mail outbox, verification and password reset | M8 | M | dev-b | M8-002, M8-003 |
| [M8-012](M8-012-license-file-and-server-identity.md) | License file and server identity in `sixm-security` | M8 | S | dev-b | M3-013 |
| [M8-013](M8-013-server-browser-api.md) | Server browser API | M8 | S | dev-b | M8-006 |
| [M8-014](M8-014-services-client-and-licensed-server-mode.md) | Services client and licensed-mode wiring in `sixm-server` | M8 | M | dev-b | M3-005, M8-005, M8-006, M8-012 |
| [M8-015](M8-015-signing-key-rotation-and-overlap.md) | Signing-key rotation and the overlap window | M8 | S | dev-b | M3-013, M8-001 |
| [M8-016](M8-016-retention-jobs.md) | Retention jobs: IP truncation, purge, expired secrets | M8 | S | dev-b | M8-002, M8-003, M8-004 |
| [M8-017](M8-017-launch-from-browser-row-with-ticket.md) | Launch from a browser row with a join ticket | M8 | M | dev-a | M5-006, M8-005, M8-007, M8-014 |
| [M8-018](M8-018-release-key-chain-verification.md) | Release-key revocation and expiry of the update manifest | M8 | S | dev-a | M5-005 |
| [M8-019](M8-019-m8-exit-test.md) | M8 exit test: register, browse, join, revoke | M8 | M | dev-b | M8-007, M8-008, M8-013, M8-014, M8-017 |
| [M8-020](M8-020-per-server-ban-list.md) | Per-server ban list | M8 | M | dev-b | M3-004, M3-005, M8-012 |
| [M8-021](M8-021-diagnostics-report-upload.md) | Diagnostics report upload endpoint | M8 | M | dev-b | M8-003, M8-009, M8-016 |
| [M8-022](M8-022-services-operations-and-runbooks.md) | Services operations: monitoring, backup/restore drill, runbooks | M8 | M | dev-b | M8-001, M8-016, M8-019 |
| [M8-023](M8-023-listing-moderation-and-server-reports.md) | Listing moderation: reserved names, report-a-server, takedown ladder | M8 | M | dev-b | M8-006, M8-013 |
| [M9-001](M9-001-spatial-index-for-interest-management.md) | Spatial index for interest management | M9 | M | dev-b | M4-005, M0-004 |
| [M9-002](M9-002-bandwidth-budget-per-client.md) | Bandwidth budget per client: accounting and ceiling enforcement | M9 | S | dev-b | M4-001, M4-002, M0-008 |
| [M9-003](M9-003-step-up-load-test-driver.md) | Step-up load test driver in `sixm-bot` | M9 | M | dev-b | M9-002, M4-005, M4-010, M0-008 |
| [M9-004](M9-004-server-per-tick-profiling-spans.md) | Server per-tick profiling spans and report | M9 | M | dev-b | M9-003, M3-006, M6-013, M0-008 |
| [M9-005](M9-005-mimalloc-benchmark-and-decision.md) | mimalloc benchmark and decision | M9 | S | dev-b | M0-004, M3-006, M9-003 |
| [M9-006](M9-006-publish-the-scaling-curve.md) | Publish the scaling curve | M9 | S | dev-b | M9-003, M9-004, M9-007, M9-008, M9-009 |
| [M9-007](M9-007-fix-top-cost-1.md) | Fix top cost #1 | M9 | M | dev-b | M9-003, M9-004 |
| [M9-008](M9-008-fix-top-cost-2.md) | Fix top cost #2 | M9 | M | dev-b | M9-003, M9-004, M9-007 |
| [M9-009](M9-009-fix-top-cost-3.md) | Fix top cost #3 | M9 | M | dev-b | M9-003, M9-004, M9-008 |
| [M9-010](M9-010-transport-decision-point.md) | Transport decision point: keep `quinn` or replace it | M9 | S | dev-b | M9-006, M9-003, M1-006 |
| [M9-011](M9-011-hot-path-allocations-and-ci-gates.md) | Hot-path allocations: removal and CI regression gates | M9 | M | dev-b | M0-004, M4-002, M9-003 |
| [M9-012](M9-012-multi-instance-trigger-check.md) | Multi-instance services: trigger check against measured capacity | M9 | S | dev-b | M8-010 |
| [M10-001](M10-001-linux-server-packaging.md) | Linux server packaging (tarball, systemd unit) | M10 | M | dev-b | M3-006, M6-010 |
| [M10-002](M10-002-linux-launcher-larp-proton.md) | Launcher on Linux: detect and start larp Proton | M10 | M | dev-a | M1-012, M5-002, M5-003 |
| [M10-003](M10-003-proton-client-fixes.md) | Client fixes under Proton from spike 12 | M10 | M | dev-a | M1-012, M2-004 |
| [M10-004](M10-004-victory-host-profile.md) | VIctory host profile (if supported) | M10 | M | dev-a | M1-011, M2-004, M5-002 |
| [M10-005](M10-005-d1-exit-test-linux-client.md) | D1 exit test on Linux client | M10 | M | dev-a, dev-b | M4-012, M10-001, M10-002, M10-003 |
| [M10-006](M10-006-sixm-uri-handler-linux.md) | `sixm://` handler on Linux through an XDG desktop entry | M10 | S | dev-a | M5-006, M10-002 |
| [M10-007](M10-007-cef-under-proton-spike.md) | Spike 12 extension: CEF under larp Proton | M10 | M | dev-a | M1-012, M7-002, M7-003, M7-005 |
| [M10-008](M10-008-launcher-packaging-linux.md) | Launcher packaging and self-update on Linux | M10 | S | dev-a | M5-005, M10-002 |
| [M10-009](M10-009-linux-refresh-token-storage.md) | Refresh-token storage on Linux | M10 | M | dev-a | M8-008, M10-002 |
| [M10-010](M10-010-services-production-packaging.md) | Central services production packaging | M10 | M | dev-b | M8-001, M8-019 |
| [M10-011](M10-011-operator-guide.md) | Operator guide: hosting a game server and the central services | M10 | S | dev-b | M10-001, M10-010 |

Intentional gap: there are no M6-016 or M6-017 issues and no rows or graph nodes for them. The
numbers were retired when former items 16 (headless tests, now M7-011) and 17 (DAP debugger, now
Later) moved out of M6 ([ADR-0018](../decisions/0018-scripting-experience.md)); the gap is kept so
numbering stays stable. Do not reuse M6-016/M6-017 for new work without an ADR.

## Dependency graph

```mermaid
flowchart LR
  subgraph M0["M0 Foundation"]
    M0_001["M0-001"]
    M0_002["M0-002"]
    M0_003["M0-003"]
    M0_004["M0-004"]
    M0_005["M0-005"]
    M0_006["M0-006"]
    M0_007["M0-007"]
    M0_008["M0-008"]
    M0_009["M0-009"]
    M0_010["M0-010"]
    M0_011["M0-011"]
    M0_012["M0-012"]
  end
  subgraph M1["M1 Research spikes"]
    M1_001["M1-001"]
    M1_002["M1-002"]
    M1_003["M1-003"]
    M1_004["M1-004"]
    M1_005["M1-005"]
    M1_006["M1-006"]
    M1_007["M1-007"]
    M1_008["M1-008"]
    M1_009["M1-009"]
    M1_010["M1-010"]
    M1_011["M1-011"]
    M1_012["M1-012"]
    M1_013["M1-013"]
    M1_014["M1-014"]
  end
  subgraph M2["M2 Game API + GTA VI adapter"]
    M2_001["M2-001"]
    M2_002["M2-002"]
    M2_003["M2-003"]
    M2_004["M2-004"]
    M2_005["M2-005"]
    M2_006["M2-006"]
    M2_007["M2-007"]
    M2_008["M2-008"]
    M2_009["M2-009"]
    M2_010["M2-010"]
    M2_011["M2-011"]
    M2_012["M2-012"]
    M2_013["M2-013"]
    M2_014["M2-014"]
    M2_015["M2-015"]
    M2_016["M2-016"]
    M2_017["M2-017"]
    M2_018["M2-018"]
    M2_019["M2-019"]
    M2_020["M2-020"]
    M2_021["M2-021"]
    M2_022["M2-022"]
    M2_023["M2-023"]
  end
  subgraph M3["M3 Network core"]
    M3_001["M3-001"]
    M3_002["M3-002"]
    M3_003["M3-003"]
    M3_004["M3-004"]
    M3_005["M3-005"]
    M3_006["M3-006"]
    M3_007["M3-007"]
    M3_008["M3-008"]
    M3_009["M3-009"]
    M3_010["M3-010"]
    M3_011["M3-011"]
    M3_012["M3-012"]
    M3_013["M3-013"]
    M3_014["M3-014"]
    M3_015["M3-015"]
    M3_016["M3-016"]
    M3_017["M3-017"]
    M3_018["M3-018"]
    M3_019["M3-019"]
    M3_020["M3-020"]
    M3_021["M3-021"]
    M3_022["M3-022"]
    M3_023["M3-023"]
    M3_024["M3-024"]
  end
  subgraph M4["M4 Sync v1 = MVP"]
    M4_001["M4-001"]
    M4_002["M4-002"]
    M4_003["M4-003"]
    M4_004["M4-004"]
    M4_005["M4-005"]
    M4_006["M4-006"]
    M4_007["M4-007"]
    M4_008["M4-008"]
    M4_009["M4-009"]
    M4_010["M4-010"]
    M4_011["M4-011"]
    M4_012["M4-012"]
    M4_013["M4-013"]
    M4_014["M4-014"]
    M4_015["M4-015"]
    M4_016["M4-016"]
    M4_017["M4-017"]
    M4_018["M4-018"]
  end
  subgraph M5["M5 Launcher v1"]
    M5_001["M5-001"]
    M5_002["M5-002"]
    M5_003["M5-003"]
    M5_004["M5-004"]
    M5_005["M5-005"]
    M5_006["M5-006"]
    M5_007["M5-007"]
    M5_008["M5-008"]
    M5_009["M5-009"]
    M5_010["M5-010"]
    M5_011["M5-011"]
    M5_012["M5-012"]
    M5_013["M5-013"]
    M5_014["M5-014"]
    M5_015["M5-015"]
    M5_016["M5-016"]
    M5_017["M5-017"]
    M5_018["M5-018"]
    M5_019["M5-019"]
    M5_020["M5-020"]
    M5_021["M5-021"]
  end
  subgraph M6["M6 Scripting v1"]
    M6_001["M6-001"]
    M6_002["M6-002"]
    M6_003["M6-003"]
    M6_004["M6-004"]
    M6_005["M6-005"]
    M6_006["M6-006"]
    M6_007["M6-007"]
    M6_008["M6-008"]
    M6_009["M6-009"]
    M6_010["M6-010"]
    M6_011["M6-011"]
    M6_012["M6-012"]
    M6_013["M6-013"]
    M6_014["M6-014"]
    M6_015["M6-015"]
    M6_018["M6-018"]
    M6_019["M6-019"]
    M6_020["M6-020"]
    M6_021["M6-021"]
    M6_022["M6-022"]
    M6_023["M6-023"]
    M6_024["M6-024"]
    M6_025["M6-025"]
    M6_026["M6-026"]
    M6_027["M6-027"]
    M6_028["M6-028"]
    M6_029["M6-029"]
    M6_030["M6-030"]
  end
  subgraph M7["M7 UI v1"]
    M7_001["M7-001"]
    M7_002["M7-002"]
    M7_003["M7-003"]
    M7_004["M7-004"]
    M7_005["M7-005"]
    M7_006["M7-006"]
    M7_007["M7-007"]
    M7_008["M7-008"]
    M7_009["M7-009"]
    M7_010["M7-010"]
    M7_011["M7-011"]
    M7_012["M7-012"]
    M7_013["M7-013"]
    M7_014["M7-014"]
    M7_015["M7-015"]
    M7_016["M7-016"]
    M7_017["M7-017"]
  end
  subgraph M8["M8 Central services"]
    M8_001["M8-001"]
    M8_002["M8-002"]
    M8_003["M8-003"]
    M8_004["M8-004"]
    M8_005["M8-005"]
    M8_006["M8-006"]
    M8_007["M8-007"]
    M8_008["M8-008"]
    M8_009["M8-009"]
    M8_010["M8-010"]
    M8_011["M8-011"]
    M8_012["M8-012"]
    M8_013["M8-013"]
    M8_014["M8-014"]
    M8_015["M8-015"]
    M8_016["M8-016"]
    M8_017["M8-017"]
    M8_018["M8-018"]
    M8_019["M8-019"]
    M8_020["M8-020"]
    M8_021["M8-021"]
    M8_022["M8-022"]
    M8_023["M8-023"]
  end
  subgraph M9["M9 Scale"]
    M9_001["M9-001"]
    M9_002["M9-002"]
    M9_003["M9-003"]
    M9_004["M9-004"]
    M9_005["M9-005"]
    M9_006["M9-006"]
    M9_007["M9-007"]
    M9_008["M9-008"]
    M9_009["M9-009"]
    M9_010["M9-010"]
    M9_011["M9-011"]
    M9_012["M9-012"]
  end
  subgraph M10["M10 Platforms"]
    M10_001["M10-001"]
    M10_002["M10-002"]
    M10_003["M10-003"]
    M10_004["M10-004"]
    M10_005["M10-005"]
    M10_006["M10-006"]
    M10_007["M10-007"]
    M10_008["M10-008"]
    M10_009["M10-009"]
    M10_010["M10-010"]
    M10_011["M10-011"]
  end
  M0_007 --> M0_001
  M0_007 --> M0_002
  M0_007 --> M0_003
  M0_001 --> M0_004
  M0_007 --> M0_008
  M0_001 --> M0_009
  M0_007 --> M0_010
  M0_001 --> M1_001
  M0_010 --> M1_001
  M1_001 --> M1_002
  M1_001 --> M1_003
  M1_002 --> M1_003
  M1_001 --> M1_004
  M1_002 --> M1_004
  M1_004 --> M1_005
  M1_001 --> M1_006
  M1_001 --> M1_007
  M1_007 --> M1_008
  M1_001 --> M1_009
  M1_003 --> M1_010
  M1_001 --> M1_011
  M1_001 --> M1_012
  M1_004 --> M1_012
  M1_006 --> M1_012
  M1_007 --> M1_012
  M1_008 --> M1_012
  M1_001 --> M1_013
  M1_002 --> M1_013
  M1_003 --> M1_013
  M1_004 --> M1_013
  M1_005 --> M1_013
  M1_006 --> M1_013
  M1_007 --> M1_013
  M1_008 --> M1_013
  M1_009 --> M1_013
  M1_010 --> M1_013
  M1_011 --> M1_013
  M1_012 --> M1_013
  M0_003 --> M2_001
  M1_002 --> M2_002
  M0_002 --> M2_002
  M1_001 --> M2_003
  M1_002 --> M2_003
  M0_001 --> M2_003
  M1_001 --> M2_004
  M0_002 --> M2_004
  M1_001 --> M2_005
  M1_003 --> M2_005
  M1_002 --> M2_006
  M1_004 --> M2_006
  M1_004 --> M2_007
  M2_002 --> M2_007
  M2_006 --> M2_007
  M0_004 --> M2_007
  M1_002 --> M2_008
  M1_004 --> M2_008
  M1_003 --> M2_009
  M1_004 --> M2_009
  M2_005 --> M2_009
  M2_006 --> M2_009
  M0_001 --> M2_009
  M2_009 --> M2_010
  M2_007 --> M2_010
  M1_003 --> M2_010
  M1_004 --> M2_010
  M1_004 --> M2_011
  M2_007 --> M2_011
  M2_002 --> M2_011
  M1_005 --> M2_012
  M2_007 --> M2_012
  M2_008 --> M2_012
  M2_002 --> M2_012
  M0_008 --> M2_012
  M2_012 --> M2_013
  M2_011 --> M2_013
  M1_009 --> M2_014
  M2_005 --> M2_014
  M2_001 --> M2_014
  M1_001 --> M2_015
  M0_010 --> M2_015
  M0_007 --> M2_015
  M2_002 --> M2_016
  M2_006 --> M2_016
  M0_007 --> M2_017
  M1_001 --> M2_017
  M2_003 --> M2_017
  M2_012 --> M2_018
  M1_005 --> M2_018
  M2_002 --> M2_018
  M0_008 --> M2_019
  M1_003 --> M2_019
  M2_009 --> M2_019
  M2_003 --> M2_020
  M2_006 --> M2_020
  M2_007 --> M2_020
  M2_009 --> M2_020
  M2_012 --> M2_020
  M2_011 --> M2_021
  M2_012 --> M2_021
  M2_013 --> M2_021
  M2_017 --> M2_021
  M2_018 --> M2_021
  M0_003 --> M3_001
  M0_004 --> M3_002
  M3_001 --> M3_002
  M0_004 --> M3_003
  M3_001 --> M3_003
  M3_001 --> M3_004
  M3_003 --> M3_004
  M3_005 --> M3_004
  M3_001 --> M3_005
  M3_010 --> M3_005
  M3_003 --> M3_006
  M3_004 --> M3_006
  M3_007 --> M3_006
  M0_007 --> M3_006
  M0_008 --> M3_006
  M3_015 --> M3_007
  M0_004 --> M3_007
  M2_001 --> M3_008
  M3_004 --> M3_008
  M3_012 --> M3_008
  M3_003 --> M3_009
  M3_008 --> M3_009
  M0_002 --> M3_010
  M0_003 --> M3_010
  M0_004 --> M3_010
  M0_008 --> M3_011
  M3_006 --> M3_011
  M0_007 --> M3_012
  M3_001 --> M3_012
  M3_015 --> M3_012
  M3_010 --> M3_013
  M3_001 --> M3_014
  M3_003 --> M3_014
  M0_007 --> M3_014
  M0_003 --> M3_015
  M3_001 --> M3_016
  M3_002 --> M3_016
  M3_015 --> M3_016
  M0_004 --> M3_016
  M3_001 --> M3_017
  M3_010 --> M3_017
  M3_003 --> M3_018
  M3_013 --> M3_018
  M3_013 --> M3_019
  M3_014 --> M3_020
  M3_003 --> M3_020
  M0_007 --> M3_020
  M3_020 --> M3_021
  M0_007 --> M3_021
  M3_008 --> M3_022
  M3_014 --> M3_022
  M3_020 --> M3_022
  M3_021 --> M3_022
  M1_006 --> M3_023
  M3_003 --> M3_023
  M3_008 --> M3_023
  M3_004 --> M3_024
  M3_005 --> M3_024
  M3_006 --> M3_024
  M3_007 --> M3_024
  M3_008 --> M3_024
  M3_009 --> M3_024
  M3_010 --> M3_024
  M3_011 --> M3_024
  M3_016 --> M3_024
  M3_002 --> M4_001
  M3_007 --> M4_001
  M3_016 --> M4_001
  M4_013 --> M4_001
  M4_001 --> M4_002
  M3_001 --> M4_002
  M3_002 --> M4_002
  M3_001 --> M4_003
  M3_007 --> M4_003
  M4_013 --> M4_003
  M3_007 --> M4_004
  M4_003 --> M4_004
  M1_005 --> M4_005
  M3_001 --> M4_005
  M3_007 --> M4_005
  M4_013 --> M4_005
  M3_002 --> M4_006
  M4_001 --> M4_006
  M2_013 --> M4_006
  M1_005 --> M4_007
  M2_012 --> M4_007
  M3_004 --> M4_007
  M4_001 --> M4_007
  M4_006 --> M4_007
  M2_013 --> M4_008
  M4_003 --> M4_008
  M4_007 --> M4_008
  M3_012 --> M4_009
  M4_006 --> M4_009
  M4_007 --> M4_009
  M3_008 --> M4_010
  M3_014 --> M4_010
  M4_007 --> M4_010
  M4_008 --> M4_010
  M0_008 --> M4_011
  M4_006 --> M4_011
  M4_007 --> M4_011
  M4_001 --> M4_012
  M4_002 --> M4_012
  M4_003 --> M4_012
  M4_004 --> M4_012
  M4_005 --> M4_012
  M4_006 --> M4_012
  M4_007 --> M4_012
  M4_008 --> M4_012
  M4_009 --> M4_012
  M4_010 --> M4_012
  M4_011 --> M4_012
  M4_013 --> M4_012
  M4_014 --> M4_012
  M4_015 --> M4_012
  M3_007 --> M4_013
  M4_009 --> M4_014
  M4_006 --> M4_015
  M4_007 --> M4_015
  M3_001 --> M4_015
  M1_011 --> M5_002
  M5_010 --> M5_002
  M5_010 --> M5_003
  M5_015 --> M5_003
  M5_003 --> M5_004
  M5_010 --> M5_004
  M3_013 --> M5_005
  M5_010 --> M5_005
  M3_001 --> M5_006
  M5_010 --> M5_006
  M2_017 --> M5_007
  M5_003 --> M5_007
  M5_006 --> M5_007
  M0_001 --> M5_008
  M0_007 --> M5_008
  M2_017 --> M5_008
  M5_010 --> M5_008
  M5_001 --> M5_009
  M5_002 --> M5_009
  M5_004 --> M5_009
  M5_006 --> M5_009
  M5_007 --> M5_009
  M5_008 --> M5_009
  M5_011 --> M5_009
  M2_004 --> M5_010
  M5_002 --> M5_011
  M5_010 --> M5_011
  M5_003 --> M5_012
  M5_005 --> M5_012
  M5_001 --> M5_013
  M5_005 --> M5_013
  M5_012 --> M5_013
  M1_011 --> M5_014
  M5_006 --> M5_014
  M5_010 --> M5_014
  M5_015 --> M5_014
  M5_010 --> M5_015
  M5_001 --> M5_016
  M5_006 --> M5_016
  M5_015 --> M5_016
  M5_001 --> M5_017
  M5_005 --> M5_017
  M5_007 --> M5_017
  M4_012 --> M5_018
  M5_001 --> M5_018
  M5_002 --> M5_018
  M5_003 --> M5_018
  M5_004 --> M5_018
  M5_005 --> M5_018
  M5_006 --> M5_018
  M5_007 --> M5_018
  M5_008 --> M5_018
  M5_009 --> M5_018
  M5_011 --> M5_018
  M5_012 --> M5_018
  M5_014 --> M5_018
  M5_016 --> M5_018
  M5_017 --> M5_018
  M5_019 --> M5_018
  M5_006 --> M5_019
  M2_017 --> M5_019
  M4_007 --> M5_019
  M6_001 --> M6_002
  M6_001 --> M6_003
  M6_003 --> M6_004
  M6_020 --> M6_004
  M6_008 --> M6_004
  M6_001 --> M6_005
  M1_010 --> M6_005
  M0_004 --> M6_005
  M6_020 --> M6_006
  M6_021 --> M6_007
  M6_022 --> M6_007
  M3_003 --> M6_007
  M6_021 --> M6_008
  M6_004 --> M6_009
  M4_005 --> M6_009
  M6_019 --> M6_010
  M6_003 --> M6_010
  M6_020 --> M6_011
  M2_001 --> M6_011
  M2_009 --> M6_011
  M2_012 --> M6_011
  M1_003 --> M6_011
  M1_005 --> M6_011
  M1_010 --> M6_011
  M6_005 --> M6_012
  M6_004 --> M6_013
  M6_009 --> M6_013
  M6_004 --> M6_014
  M6_003 --> M6_015
  M6_004 --> M6_015
  M6_026 --> M6_015
  M6_005 --> M6_018
  M6_020 --> M6_018
  M6_022 --> M6_018
  M6_002 --> M6_019
  M6_002 --> M6_020
  M6_005 --> M6_020
  M6_006 --> M6_021
  M3_010 --> M6_022
  M6_019 --> M6_022
  M6_019 --> M6_023
  M6_020 --> M6_023
  M6_004 --> M6_024
  M6_007 --> M6_025
  M6_008 --> M6_025
  M6_009 --> M6_025
  M6_010 --> M6_025
  M6_011 --> M6_025
  M6_012 --> M6_025
  M6_013 --> M6_025
  M6_014 --> M6_025
  M6_003 --> M6_026
  M3_013 --> M6_026
  M0_002 --> M7_001
  M1_008 --> M7_002
  M0_001 --> M7_002
  M7_001 --> M7_002
  M1_008 --> M7_003
  M7_002 --> M7_003
  M7_012 --> M7_003
  M1_008 --> M7_004
  M7_002 --> M7_004
  M1_007 --> M7_005
  M2_005 --> M7_005
  M7_003 --> M7_005
  M7_012 --> M7_005
  M7_013 --> M7_005
  M1_009 --> M7_006
  M2_014 --> M7_006
  M7_001 --> M7_006
  M7_012 --> M7_006
  M6_011 --> M7_007
  M7_001 --> M7_007
  M7_002 --> M7_007
  M6_002 --> M7_008
  M6_011 --> M7_008
  M7_001 --> M7_008
  M1_008 --> M7_009
  M7_004 --> M7_009
  M7_012 --> M7_009
  M0_004 --> M7_010
  M0_008 --> M7_010
  M7_003 --> M7_010
  M7_005 --> M7_010
  M7_013 --> M7_010
  M3_008 --> M7_011
  M6_011 --> M7_011
  M6_015 --> M7_011
  M1_008 --> M7_012
  M7_002 --> M7_012
  M7_004 --> M7_012
  M1_007 --> M7_013
  M2_005 --> M7_013
  M1_008 --> M7_014
  M7_003 --> M7_014
  M7_013 --> M7_014
  M7_001 --> M7_015
  M6_011 --> M7_015
  M7_005 --> M7_016
  M7_003 --> M7_017
  M7_004 --> M7_017
  M7_005 --> M7_017
  M7_006 --> M7_017
  M7_007 --> M7_017
  M7_008 --> M7_017
  M7_010 --> M7_017
  M7_012 --> M7_017
  M7_015 --> M7_017
  M0_001 --> M8_001
  M0_002 --> M8_001
  M0_007 --> M8_001
  M8_001 --> M8_002
  M8_002 --> M8_003
  M3_013 --> M8_003
  M8_001 --> M8_004
  M8_012 --> M8_004
  M3_013 --> M8_004
  M8_003 --> M8_005
  M8_004 --> M8_005
  M3_013 --> M8_005
  M8_004 --> M8_006
  M3_013 --> M8_006
  M5_001 --> M8_007
  M8_013 --> M8_007
  M8_014 --> M8_007
  M5_001 --> M8_008
  M8_003 --> M8_008
  M8_014 --> M8_008
  M3_010 --> M8_009
  M8_003 --> M8_009
  M8_006 --> M8_009
  M3_008 --> M8_010
  M8_006 --> M8_010
  M8_002 --> M8_011
  M8_003 --> M8_011
  M3_013 --> M8_012
  M8_006 --> M8_013
  M3_005 --> M8_014
  M8_005 --> M8_014
  M8_006 --> M8_014
  M8_012 --> M8_014
  M3_013 --> M8_015
  M8_001 --> M8_015
  M8_002 --> M8_016
  M8_003 --> M8_016
  M8_004 --> M8_016
  M5_006 --> M8_017
  M8_005 --> M8_017
  M8_007 --> M8_017
  M8_014 --> M8_017
  M5_005 --> M8_018
  M8_007 --> M8_019
  M8_008 --> M8_019
  M8_013 --> M8_019
  M8_014 --> M8_019
  M8_017 --> M8_019
  M4_005 --> M9_001
  M0_004 --> M9_001
  M4_001 --> M9_002
  M4_002 --> M9_002
  M0_008 --> M9_002
  M9_002 --> M9_003
  M4_005 --> M9_003
  M4_010 --> M9_003
  M0_008 --> M9_003
  M9_003 --> M9_004
  M3_006 --> M9_004
  M6_013 --> M9_004
  M0_008 --> M9_004
  M0_004 --> M9_005
  M3_006 --> M9_005
  M9_003 --> M9_005
  M9_003 --> M9_006
  M9_004 --> M9_006
  M9_007 --> M9_006
  M9_008 --> M9_006
  M9_009 --> M9_006
  M9_003 --> M9_007
  M9_004 --> M9_007
  M9_003 --> M9_008
  M9_004 --> M9_008
  M9_007 --> M9_008
  M9_003 --> M9_009
  M9_004 --> M9_009
  M9_008 --> M9_009
  M9_006 --> M9_010
  M9_003 --> M9_010
  M1_006 --> M9_010
  M0_004 --> M9_011
  M4_002 --> M9_011
  M9_003 --> M9_011
  M3_006 --> M10_001
  M6_010 --> M10_001
  M1_012 --> M10_002
  M5_002 --> M10_002
  M5_003 --> M10_002
  M1_012 --> M10_003
  M2_004 --> M10_003
  M1_011 --> M10_004
  M2_004 --> M10_004
  M5_002 --> M10_004
  M4_012 --> M10_005
  M10_001 --> M10_005
  M10_002 --> M10_005
  M10_003 --> M10_005
  M5_006 --> M10_006
  M10_002 --> M10_006
  M1_012 --> M10_007
  M7_002 --> M10_007
  M7_003 --> M10_007
  M7_005 --> M10_007
  M5_005 --> M10_008
  M10_002 --> M10_008
  M0_006 --> M0_011
  M0_005 --> M0_012
  M1_004 --> M1_014
  M1_014 --> M2_022
  M2_002 --> M2_022
  M2_007 --> M2_022
  M2_009 --> M2_022
  M1_014 --> M2_023
  M2_002 --> M2_023
  M2_007 --> M2_023
  M2_009 --> M2_023
  M3_001 --> M4_016
  M3_007 --> M4_016
  M4_005 --> M4_016
  M4_013 --> M4_016
  M3_001 --> M4_017
  M2_023 --> M4_017
  M4_007 --> M4_017
  M3_003 --> M4_018
  M3_004 --> M4_018
  M4_003 --> M4_018
  M4_004 --> M4_018
  M5_005 --> M5_020
  M5_012 --> M5_020
  M5_013 --> M5_020
  M5_020 --> M5_021
  M6_003 --> M6_027
  M6_026 --> M6_027
  M3_003 --> M6_027
  M6_001 --> M6_028
  M6_019 --> M6_028
  M6_020 --> M6_028
  M6_004 --> M6_028
  M6_019 --> M6_029
  M6_010 --> M6_029
  M6_008 --> M6_029
  M6_015 --> M6_030
  M6_020 --> M6_030
  M6_026 --> M6_030
  M6_027 --> M6_030
  M6_028 --> M6_030
  M6_029 --> M6_030
  M3_004 --> M8_020
  M3_005 --> M8_020
  M8_012 --> M8_020
  M8_003 --> M8_021
  M8_009 --> M8_021
  M8_016 --> M8_021
  M8_001 --> M8_022
  M8_016 --> M8_022
  M8_019 --> M8_022
  M8_006 --> M8_023
  M8_013 --> M8_023
  M8_010 --> M9_012
  M8_008 --> M10_009
  M10_002 --> M10_009
  M8_001 --> M10_010
  M8_019 --> M10_010
  M10_001 --> M10_011
  M10_010 --> M10_011
```
