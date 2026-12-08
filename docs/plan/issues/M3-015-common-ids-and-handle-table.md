# `sixm-common` ids and the per-client entity handle table

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-common, area/sixm-proto, type/feature
- Size: S
- Depends on: M0-003
- Budget: B5 (<= 16.6 ms CPU per tick; the handle lookup sits inside the per-record encode path)

## Context

Two id spaces exist and confusing them corrupts state. The server's `EntityId` is a 20-bit index plus a
12-bit generation and is stable for the entity's life in `sixm-world`
([networking.md §5.1](../networking.md#51-primitives)). The wire's `EntityHandle` is a 12-bit
client-local index plus a 4-bit generation, 16 bits on the datagram, and it means "the 4 096 things
this client is currently tracking" — a number the server chooses per client, never a global id
([networking.md §5.3](../networking.md#53-ped-record)).

The handle table is what keeps a snapshot small and a stale reference detectable: a client that has
never seen entity X gets a fresh handle, and a handle whose entity left must never be reissued to a
different entity, because `EntityExit` removes it from the client and from the baseline ring
([networking.md §6](../networking.md#6-delta-compression-against-acked-baselines) item 6). The 4-bit
generation is the guard against a late datagram resurrecting the wrong ped.

`EntityId`, `ClientId`, `SessionId` and `Tick` are shared values, so they live in `sixm-common`, whose
charter is "logging setup, config loading, shared ids; nothing else"
([00-context.md §5.2](../../bootstrap/00-context.md)). The handle table is a wire concern and lives in
`sixm-proto`.

## Scope

- `crates/core/common/src/id.rs`: `EntityId` (index 20 bits, generation 12 bits, checked constructor),
  `ClientId`, `SessionId`, `Tick` with wrapping arithmetic and the 4.5-year wrap at 30 Hz documented.
- `crates/core/common/src/lib.rs`: re-export of the above.
- `crates/core/proto/src/handle.rs`: `EntityHandle` and the per-client handle table — allocate on first
  sight, free on exit, generation bump on reuse, capacity check against the 4 096 handles the 12-bit
  index allows, and the lookup the record encoder calls.
- `crates/core/proto/tests/handle.rs`.

## Out of scope

- The world's own free list and column arrays (M3-007); this issue provides the ids, not the store.
- The snapshot record that carries a handle (M3-016) and the delta logic that decides when a full
  record is sent (M4-002).
- The client-side handle map used to resolve a handle to a remote entity (M4, `sixm-client-core`).
- The 18/14 bit split alternative, which is M4's answer to open question 9 only if the 4-bit client
  generation wraps too fast.

## Acceptance criteria

- Unit tests on `EntityId`: the checked constructor rejects an index over 20 bits and a generation over
  12 bits; `Tick` addition wraps and a wrapped comparison orders correctly across the wrap.
- Unit tests on the handle table: a first sighting allocates, a second sighting returns the same handle,
  an exit frees it, and the next allocation of that slot carries a different generation — a test that
  resolves a released handle returns nothing rather than a different entity.
- The table refuses to allocate past 4 096 live handles and reports the refusal as an error the caller
  can act on (interest management will treat it as "shrink the set", in M4).
- Stale-handle rejection: a handle captured before a release and looked up after the slot is reused
  resolves to nothing in 100 000 randomised cycles with a seeded generator.
- The generation bump happens on reuse even when the new entity is of the same kind, asserted
  explicitly, because "same kind, same slot" is the case that reaches a bug in the field.
- The [networking.md §1](../networking.md#1-crates-and-modules) rules hold: `sixm-common` gains no
  dependency beyond what M0 gave it, `sixm-proto` still depends on `sixm-common` only, and
  `cargo xtask layering` passes.
- The lookup is on the per-record encode path, so it is covered by M3-016's `encode_ped_record`
  benchmark (budget B5): the handle path adds no allocation and the benchmark's number includes it. A
  dedicated handle benchmark is not required; if the encode bench cannot show the difference, add one to
  `crates/core/proto/benches/`.

## Notes / references

- Networking work order row 1 groups "handle table with a free list" under `sixm-common::id`, while the
  module tree of the same document puts the table in `crates/core/proto/src/handle.rs`. This issue
  follows the tree, because a per-client wire table is not a shared id.
- Open question 9 of [networking.md](../networking.md#open-questions) (how often the 4-bit generation
  wraps in a busy scenario) is measured in M4 and changes the bit split only if M4 says so.
- `EntityId`'s bit split is asserted in a test as `20 + 12`, because `sixm-world` and the position log
  both derive their storage widths from it.
