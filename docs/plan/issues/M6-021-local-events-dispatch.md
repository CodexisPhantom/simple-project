# Local events: `AddEventHandler`, `TriggerEvent`, per-handler isolation

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: S
- Depends on: M6-006
- Budget: B5 (<= 16.6 ms CPU per tick)

## Context

Local events never leave the process and are unrestricted: `AddEventHandler`, `RemoveEventHandler` and
`TriggerEvent`, with two handlers both firing and a failing handler not stopping the next
([scripting.md](../scripting.md#6-fivem-concepts-kept),
[scripting.md](../scripting.md#101-net-events)). They are also the primitive the net path dispatches
through, and the mechanism `onResourceStart`/`onResourceStop` use across resources. This is scripting
work-order step 7, which has no frozen M6 title of its own; the frozen "net events" issue is the network
half and would be two M-sized steps in one issue if the two were merged.

## Scope

- `crates/core/scripting/src/events.rs`: the local registry, `AddEventHandler`, `RemoveEventHandler`,
  `TriggerEvent`, dispatch to every handler, each a thread of its own, the handler count for the profiler
  row.
- The resource lifecycle hooks `onResourceStart`/`onResourceStop` delivered as local events to the other
  resources' handlers, called from M6-004's start and stop.
- `crates/core/scripting/src/host.rs`: `dispatch_event`'s local branch, and the `events` glue entry points
  that reach it.
- `crates/core/scripting/benches/event.rs`: `event/dispatch_local`.

## Out of scope

- Net events, `RegisterNetEvent`, the declared directions, the schema validation and the rate limits:
  M6-007. This issue gives it the dispatch primitive.
- The export registry and commands: M6-008.
- A per-event payload schema for local events: local events are untyped strings and a Lua table, as in
  FiveM ([scripting.md](../scripting.md#6-fivem-concepts-kept)).

## Acceptance criteria

- `cargo test -p sixm-scripting --test local_events` asserts add and remove, two handlers both firing,
  `RemoveEventHandler` inside a handler affecting only later triggers, and a handler that errors being
  reported as a `ScriptError` while the next handler still runs.
- `TriggerEvent` on a name with no handler is not an error and does not allocate a registry entry beyond
  the payload: asserted by a test.
- 1 000 local events do not leak handlers: the registry's size is asserted before and after
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 7).
- `onResourceStart` and `onResourceStop` reach another resource's handler once per transition, asserted
  through M6-004's lifecycle in an integration test.
- `cargo bench -p sixm-scripting --bench event` asserts `event/dispatch_local` <= 5 µs in its body.
- Dispatch leaves nothing behind: the state holds as much after 1 000 events as after 200. It does
  allocate: a handler is a coroutine with a table of its own, both in the memory of the state.

## Notes / references

- Spikes that can change this issue: none.
- Budget mapping: 5 µs per dispatch sits inside B5's 16.6 ms tick; a resource dispatching hundreds of
  events per tick is bounded by its own 0.5 ms slice.
- Step 7's "Depends on: 6" is honoured (M6-006, the scheduler, because a handler runs as a coroutine body
  and `Wait` inside a handler must reach the scheduler).
- The plan's step 7 row does not mention the lifecycle hooks; they are added here because
  [scripting.md](../scripting.md#4-flows) step 11 requires `onResourceStart` and
  no other issue owns it.
