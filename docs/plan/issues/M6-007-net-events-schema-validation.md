# Net events with schema validation and rate limits

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/net, type/feature, status/provisional
- Size: M
- Depends on: M6-021, M6-022, M3-003
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 hot-loop allocations per tick)

## Context

A net event is declared in the manifest with a direction, a rate and a field schema; the server validates
before a handler sees it, a violation is dropped and counted, and 64 rate or 16 schema violations in 60 s
disconnect the client ([scripting.md](../scripting.md#101-net-events),
[scripting.md](../scripting.md#42-net-event-round-trip-with-a-schema-violation),
[security.md](../security.md#51-events)). The direction is declared precisely so a spoofed direction is
impossible. This is work-order step 9, the first M6 traffic on the wire; it is also the deliverable the M6
exit criterion names first ("net events with schemas").

## Scope

- `crates/core/scripting/src/events.rs`: `RegisterNetEvent`, `TriggerServerEvent`,
  `TriggerClientEvent`, the declared-direction check, the undeclared-event refusal at start, the
  per-event and per-session bucket wiring, the violation counting and the disconnect policy.
- `crates/core/scripting/src/host.rs`: `dispatch_event` on the server and the client's send path, each
  handler in its own `xpcall`.
- `crates/core/proto`: the event frame the payload travels in, if M3-001 did not reserve it; the
  resource-scoped attachment of a frame to a session's resource set.
- `crates/core/scripting/benches/event.rs`: `event/net_round_trip`.
- `sixm-bot` scenario: two bots exchanging events at the limit for 60 s (uses M3-008's fake game).

## Out of scope

- Local, in-process events: M6-021.
- The schema model, its decode/encode and the token-bucket primitive: M6-022, on M3-010's limiter.
- Replicated state bags, which travel as reliable control messages: M6-009.
- The per-client bandwidth budget itself (B6) and its arithmetic: [networking.md](../networking.md).
- Resource-scoped multiplexing in the protocol: an open question below.

## Acceptance criteria

- `cargo test -p sixm-scripting --test net_events` asserts a declared direction is enforced (a client
  cannot send a `server_to_client` event), an undeclared event is refused at start rather than at the
  first trigger, and a handler error produces a `ScriptError` on the receiving side only.
- `cargo test -p sixm-resources --test event_direction` proves a manifest declaring the same event for
  both directions is rejected.
- End to end over loopback QUIC: `cargo test -p sixm-server --test event_round_trip` sends a
  client-to-server event from a `sixm-bot` client and observes the handler run; an over-rate trigger and
  a schema-violating payload are both dropped and counted, the second with the event name and the
  offending field in the log.
- The `sixm-bot` scenario asserts 512 events/s from two bots for 60 s: no disconnect, the aggregate
  bucket holds, and the two threshold disconnects are observed in a separate deliberate flood run.
- `cargo bench -p sixm-scripting --bench event` asserts `event/net_round_trip` <= 5 µs server side and
  that a 512-event second stays inside 2% of the scripting slice
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 9).
- Allocation-free steady state: a test build with the counting allocator records 0 allocations per tick
  while events at the limit flow (B8).
- A client that was never told about a resource cannot send for it: asserted in the round-trip test.

## Notes / references

- Spikes that can change this issue: none directly. M1-006 (outbound QUIC from the DLL) decides whether
  the client end reaches a server at all, and a launcher relay would change the client's send path, not
  the event layer.
- Budget mapping: the scripting slice is 4 ms of B5's 16.6 ms
  ([scripting.md](../scripting.md#44-cpu-budget)); 8 players at 64 events/s is 17 per tick × 5 µs =
  86 µs. At 64 players the same rate is 683 µs, 17% of the slice — an open question in
  [scripting.md](../scripting.md#7-spike-dependencies) that M9 answers; the validator may need a fast
  path or the default rate must drop.
- Open question: whether the protocol needs resource-scoped multiplexing (a channel id in `sixm-proto`)
  or a client's resource set can be attributed per session. Recorded in
  [scripting.md](../scripting.md#7-spike-dependencies) as depending on M3's session and version work.
- Bandwidth: the 10% share of B6 is M3's to set; if 64 events/s at 1 KiB does not fit, the defaults of
  §10.1 move ([scripting.md](../scripting.md#open-questions) question 10).
