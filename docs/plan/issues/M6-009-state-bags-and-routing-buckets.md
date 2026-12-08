# State bags and routing buckets

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/sync, type/feature, status/provisional
- Size: M
- Depends on: M6-004, M4-005
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 hot-loop allocations per tick)

## Context

Three scopes, three owners: `Entity(id).state`, `Player(id).state` and `GlobalState`, local unless marked
replicated, and the replicated ones travel as reliable `bitcode` control messages deduplicated per key,
never in the quantized snapshot path ([scripting.md](../scripting.md#104-state-bags),
[ADR-0016](../decisions/0016-base-stack.md)). Routing buckets are the same work from the other side: a
`u32` bucket partitions interest management so two buckets never see each other's entities
([scripting.md](../scripting.md#105-routing-buckets), [networking.md](../networking.md)). This issue is
work-order steps 13 and 14: the local scopes have no meaning without the caps that keep one resource from
pushing a megabyte into a delta, so the two land together.

## Scope

- `crates/core/scripting/src/state_bag.rs`: the three scopes, dirty tracking, per-key deduplication,
  the caps of [scripting.md](../scripting.md#104-state-bags) (8 KiB and 64 keys per entity, 64-byte keys,
  1 KiB values), the `Entity(id).state` metatables and their `UserData` drop, clearing with `nil`.
- `crates/core/scripting/src/state_bag.rs`: server-side authority — a client may write only bags of
  entities it owns, a foreign write is dropped and counted.
- `crates/core/scripting/src/events.rs` / `host.rs`: the replicated-write queue, coalesced per key, handed
  to `sixm-proto` control messages and drained on the client.
- The routing-bucket partition: the bucket written through `players.set_routing_bucket` (the function
  itself is M6-023's) reaches interest management (M4-005) and forces a full resync for the moved client,
  counted in the profiler.
- `crates/core/scripting/benches/state.rs`: `state/read_write` and `state/replicate_diff`.

## Out of scope

- The `players` interface's other functions (list, name, ping, kick): M6-023.
- The bitcode control-message envelope and its version pin: M3-001, and a protocol bump if it changes.
- Interest management itself: M4-005. This issue supplies the bucket predicate it reads.
- State persistence across a restart: not in v1; a hot reload drops the bags (M6-014).

## Acceptance criteria

- `cargo test -p sixm-scripting --test state_bag` asserts each cap errors with the key and the limit, a
  key over 64 bytes is refused, a foreign-entity write is dropped and counted, and `bag[k] = nil` clears
  the key locally and replicated.
- Two-resource test: both write `Entity(id).state.netWorth` and each sees the other's key through the
  metatable; a write to a non-existent key reads `nil`.
- Replication test: `cargo test -p sixm-scripting --test state_replicate` shows one dirty diff per key per
  tick, coalescing three writes into one message, and the client end observing the value.
- `sixm-bot` scenario: two bots in different buckets never receive each other's bags nor their entities;
  the same two in one bucket do. Moving a bot between buckets forces a resync, asserted by the counters.
- `cargo bench -p sixm-scripting --bench state` asserts `state/read_write` <= 1 µs and
  `state/replicate_diff` <= 2 µs per entity per tick in their bodies
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) steps 13 and 14).
- 0 allocations per tick in steady state with 64 entities carrying replicated bags (B8), measured with the
  counting allocator.

## Notes / references

- Spikes that can change this issue: none.
- Budget mapping: the diff runs once per entity per tick inside B5's 16.6 ms; 64 entities at 2 µs is
  128 µs, 3% of the server slice but 32% of its 4 ms scripting slice, which is why the per-entity cap is
  in the plan.
- The bucket identifier reaches interest management through M4-005, which owns the predicate; the plan
  records that a bucket move forces a full resync and should not be a per-frame operation
  ([scripting.md](../scripting.md#105-routing-buckets)).
- Open question: whether a bucket's entities are filtered in `sixm-sync` from the session's bucket value
  or from a per-entity bucket map. `networking.md` §3 step 3 says the session's bucket; the scripting side
  only writes the player's value, so this issue assumes the session form.
- Open question ([scripting.md](../scripting.md#open-questions) problem 9): whether one bucket per
  (session, resource, event) plus an aggregate per session lets a busy resource starve others. That
  applies to the event buckets of M6-007 and to this issue's write queue.
