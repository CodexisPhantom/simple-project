# Resource lifecycle: ensure, start, stop, restart, dependencies

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-003, M6-020, M6-008
- Budget: none

## Context

A resource is a state machine with a rollback: a failed start leaves nothing half-running, and a stop
order that is the reverse of the start order ([scripting.md](../scripting.md#9-resource-lifecycle),
[scripting.md](../scripting.md#4-flows)). This is work-order step 12, the first
step that joins the manifest, the Lua host, the registries and the console, so it is where the M6 exit
criteria around `ensure`/`start`/`stop`/`restart` become real. It is also where the operator's console
commands of [ADR-0017](../decisions/0017-fivem-spirit.md) are wired to the same code the `sixm` CLI and
`server.cfg` use.

## Scope

- `crates/core/resources/src/order.rs`: dependency graph, topological order, version conflict detection,
  cycle detection.
- `crates/core/resources/src/lifecycle.rs`: the `Absent → Starting → Started → Stopping → Stopped →
  Failed` machine, `ensure`/`start`/`stop`/`restart`, `order_for_stop`, `--force`, rollback of a
  partially started chain.
- `crates/core/resources/src/store.rs`: the installed set, name and version to package, version
  selection.
- `crates/core/scripting/src/host.rs`: the `start`/`stop` entry points `Lifecycle` calls, with registry
  rollback on a chunk error.
- `sixm-server`'s console (M3-011's skeleton): `ensure`, `start`, `stop`, `restart` and `--force`
  dispatch into `Lifecycle`, with the one-line version-plus-digest record of
  [scripting.md](../scripting.md#4-flows) step 11.

## Out of scope

- The signature and capability checks themselves: called here, implemented by M6-026 and M6-019.
- Hot reload and its fallback: M6-014.
- `resmon`, the profiler counters the lifecycle feeds: M6-013.
- The `sixm` CLI's `dev` command: M6-015.
- Downloading a missing package to the client at join, and starting client resources only from a
  promoted verified package: M6-027. This issue's lifecycle is the server-side machine; the client
  start consumes the cache M6-027 promotes.

## Acceptance criteria

- `cargo test -p sixm-resources order::` covers a diamond, a cycle, a version conflict and a missing
  dependency, each error naming the resources involved.
- `cargo test -p sixm-resources lifecycle::` proves a failed start rolls back every registry entry and
  the Lua state, and that `ResourceState::Failed` carries the reason the console prints.
- `cargo test -p sixm-resources --test lifecycle_chain` starts a three-resource `ensure` chain, stops it
  and asserts the stop order is the reverse of the start order; the same test with `force = false`
  refuses to stop a resource that has dependents.
- Start of a three-script resource, excluding chunk time, stays <= 5 ms
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 12).
- An in-process server test (`cargo test -p sixm-server --test console_resource_commands`) drives
  `ensure phone`, `restart phone` and `stop phone --force` through the console parser and observes the
  state transitions.
- `cargo xtask layering` green: `sixm-resources` does not depend on `sixm-scripting`; the trait or
  handle it calls is defined on its own side of the boundary.

## Notes / references

- Spikes that can change this issue: none. M1-010 only moves the per-chunk cost inside the 5 ms figure.
- Step 12's "Depends on: 3, 5, 11" is honoured: M6-003 (manifest), M6-020 (globals, so a chunk can
  run), M6-008 (commands, so the console path exists). `sixm-resources` cannot depend on
  `sixm-scripting` under the crate order of `00-context.md` §5.2, so the start/stop calls cross a
  trait the server crate supplies — open question, since neither plan names that trait.
- Budget: the plan names no bench file for `lifecycle/start`; the 5 ms figure is asserted in the
  integration test until M0-004's harness has a path for it.
- `resmon` and `metrics` console commands are registered by the console (M3-011,
  [observability.md](../observability.md#open-questions) question 10); this issue only adds the four
  resource directives.
