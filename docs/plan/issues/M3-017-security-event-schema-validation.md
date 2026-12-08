# `sixm-security`: declared net event schemas and payload validation

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-security, type/feature
- Size: M
- Depends on: M3-001, M3-010
- Budget: none

## Context

D7 makes every event declared, typed, schema-validated and rate-limited; the client is never trusted.
The schema model itself is pure data and belongs before anything can send an event: a resource declares
its events in its manifest (M6-003), the server validates every payload against that declaration
([security.md §5.1](../security.md#51-events)), and the same declarations generate the typed Lua stubs
(D18). None of that needs a scripting host, a socket or a game — which is why the work order puts it in
M3 even though the first caller arrives in M6-007.

The threat is concrete: an event name is attacker-controlled, its payload is attacker-sized, and a
nested table is an attacker-chosen depth. Validation therefore has hard bounds — per-field, per-payload
and per-depth — and a refusal names the field, because a server operator debugging a resource needs
that name.

## Scope

- `crates/core/security/src/event.rs`: `EventSchema`, `DeclaredEvents`, `validate` — the registry a
  server holds per resource, and the refusal reasons.
- `crates/core/security/src/event/schema.rs`: field types, decoding of the declared payload, per-field
  bounds, the nesting-depth limit and the payload-size limit.
- `crates/core/security/tests/event_validation.rs`: the table-driven test matrix.
- `crates/core/security/fuzz/fuzz_targets/event_payload.rs`: fuzz target 3 of
  [security.md §6](../security.md#6-tests), in the crate's own nightly workspace.
- The rate-limit hook point: a schema lookup returns the bucket key the caller feeds to the limiter
  from M3-010.

## Out of scope

- `resource.toml` parsing and the manifest schema (M6-003), net event transport and delivery (M6-007),
  typed Lua stubs and `xtask codegen` (M6-002).
- State bags, routing buckets, exports and commands: M6.
- Capability checks on who may send which event (`capability.rs`): M6-012's group.
- The client-side half of an event (`sixm-client-core`, M6-011).

## Acceptance criteria

- Table-driven unit test `crates/core/security/tests/event_validation.rs`: one case per field type —
  accepted at the boundary, refused one past it — and a case per refusal reason, asserting the exact
  error variant and the field name in the message (security work order row 5).
- Size limits: a payload one byte over the declared maximum is refused before any field is read; a
  declared maximum above `Limits`' ceiling is refused at declaration time, so a resource cannot widen
  its own allowance.
- Depth: a nested table at the documented depth validates, one deeper is refused with the depth in the
  message, and recursive nesting of 10 000 levels terminates without a stack overflow.
- An undeclared event name is refused; a declared event with a missing field, an extra field and a
  wrongly typed field are each refused, and none of the four panics.
- Fuzz target `event_payload` runs 100 000 executions in CI with no panic and no unbounded allocation
  (the same fuzz crate layout as the token targets).
- Validation allocates nothing per validated payload in steady state (a counting-allocator test), so a
  flood costs the rate limiter's budget and not the allocator's.

## Notes / references

- [milestones.md](../milestones.md) puts "net events with schema validation and rate limits" in M6
  (M6-007) while [security.md](../security.md) work order row 5 tags the schema model M3. The split is
  real: the model is M3 (no caller, no socket, no scripting), delivery is M6. This issue is the M3 half
  and M6-007 must not re-implement it. Reported to the plan owner as a clarification, not a conflict.
- `DeclaredEvents` is the type a resource's manifest produces and the type `sixm-scripting` reads, so
  its shape is a cross-crate API from day one; keep it in the crate doc's *Entry points* list.
- Related: [security.md §1](../security.md#1-crates-and-modules) for the module names,
  [D18](../../bootstrap/00-context.md) item 2 for why the schema doubles as type information.
