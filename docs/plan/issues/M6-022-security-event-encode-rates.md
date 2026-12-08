# `sixm-security`: event payload encode and per-declared-event rate policies

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/security, type/feature, status/provisional
- Size: S
- Depends on: M3-010, M6-019
- Budget: B5 (<= 16.6 ms CPU per tick)

## Context

The scripting side owns no copy of a schema or a bucket
([scripting.md](../scripting.md#2-public-interfaces)): `sixm-security::event` holds `EventSchema`,
`Payload`, `Scalar` and `SchemaViolation`, and `sixm-security::rate` holds the token buckets. M3 delivers
the schema model, decoding and per-field bounds plus the limiter itself
([security.md](../security.md#5-work-order) steps 5 and 6). What M6 still needs is the other direction and
the manifest's declaration forms: `encode` for the sending side, the `:min..max` refinement and container
forms of [scripting.md](../scripting.md#8-the-manifest), and the per-event `RatePolicy` derived from a
declared `rate`/`burst`. This is scripting work-order step 8, which has no frozen home; it is the piece
M6-007 consumes.

## Scope

- `crates/core/security/src/event.rs` and `event/schema.rs`: `EventSchema::encode`, the refinement and
  container forms (`string:n..m`, `list<T>`, `optional<T>`, `enum(a,b,c)`, `vector3`), the whole-payload
  caps (32 fields, 1 KiB, 64-byte names, 64 elements), and `SchemaViolation` naming the field and the kind.
- `crates/core/security/src/event.rs`: `DeclaredEvents` — the set a manifest declares, with directions, so
  an undeclared event is refused at start rather than at the first trigger.
- `crates/core/security/src/rate.rs`: the `RatePolicy` derived from a declared rate and burst, the
  `BucketKey::Event` shape with the session added
  ([scripting.md](../scripting.md#101-net-events)), and the aggregate `BucketKey::Connection` per session.
- `crates/core/security/tests/event_validation.rs`: the table of accept and reject cases, extended.

## Out of scope

- The token-bucket implementation, its sweep and its three key kinds: M3-010. This issue supplies the
  policy and the key shape only.
- The decode path, which is M3's and already runs before any allocation
  ([security.md](../security.md#51-events)).
- Dropping, counting, logging and the disconnect thresholds: M6-007.
- The wire frame the encoded bytes travel in: M6-007 with `sixm-proto`.

## Acceptance criteria

- `cargo test -p sixm-security --test event_validation` covers every rule of the manifest type table: each
  accepts the valid value and rejects with the field name and kind `SchemaViolation`.
- Round trip: for every fixture payload, `validate(encode(p)) == p`, and a payload one byte over the cap
  fails at `encode` with the field named.
- The caps are enforced as a protocol constant, not per resource: a 33-field payload and a 1 KiB + 1 byte
  payload both fail before any allocation, asserted with the counting allocator.
- `RatePolicy` from `rate = 8, burst = 16` allows exactly a burst then refills at 8/s; boundary arithmetic
  is asserted at the boundary values and at 1 s, 10 s and 60 s.
- `DeclaredEvents` refuses an event the manifest did not declare, at start, with the event name in the
  message; asserted against a fixture manifest.
- `cargo bench` figure: the step 8 row's `event/validate` <= 5 µs for an eight-field payload is asserted in
  `benches/event.rs` (the file lands with M6-021; this issue adds its case).

## Notes / references

- Spikes that can change this issue: none. M1-010 does not reach the schema path; the cost of validation is
  measured on the target hardware by the bench above.
- Budget mapping: the 5 µs figure is the one [scripting.md](../scripting.md#101-net-events) uses to derive
  2% of the 4 ms scripting slice at 8 players; at 64 players the same number is 17% of the slice, which is
  why [scripting.md](../scripting.md#7-spike-dependencies) expects a fast path or a lower default rate.
- Size note: the plan calls step 8 M. It is marked S here because M3-010 and M3's step 5 already deliver the
  limiter and the decoder; if M3 left `event.rs` or `rate.rs` unimplemented, this issue inherits that work
  and should be resized to M at that point — flagged rather than pre-emptively inflated.
- Open question ([scripting.md](../scripting.md#open-questions) question 9): whether one bucket per
  (session, resource, event) plus one aggregate per session lets one resource starve the others; settled
  here, revisited with M9's numbers.
