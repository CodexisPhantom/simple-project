# Server browser API

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: S
- Depends on: M8-006
- Budget: none

## Context

Two read endpoints, read by the launcher now and by the in-game browser in M7
([services.md §7](../services.md#7-server-browser-api)). The staleness rule is the interesting part: a
listing is visible only when its heartbeat is younger than 90 seconds *and* its license is active, so the
read path enforces liveness that the sweeper only tidies up. The detail endpoint is conditional —
`?digest=` matching the last heartbeat's `info_digest` returns nothing, so a client that already caches the
detail transfers no body.

The listing size is bounded at 230 bytes by its fields, which is what makes 50 rows ≈ 11.5 KB of `bitcode`
and 500 launchers at 2/min ≈ 17 GB/day. A field added to a listing changes that arithmetic, so the size
test is the guard, not decoration.

## Scope

- `crates/core/central/src/browser.rs`: `GET /v1/servers` — 50 per page, filters on region, tag, protocol
  version and a substring match on name, sort by players online or by name, `listed` semantics as above.
- `crates/core/central/src/browser.rs`: `GET /v1/servers/{id}` — the detail document (the server's `info`
  JSON, capped at 1 KiB at write time in M8-006), conditional on `?digest=` matching `info_digest`.
- `crates/core/central/src/browser.rs`: the field whitelist — name, address, region, tags, counts,
  protocol version, the server's public key, `last_heartbeat_at`. Never the operator's email, the license
  id, the source IP or the abuse counters.
- `crates/core/central/src/browser.rs`: the response structs in pinned `bitcode`, with a JSON rendering
  behind a query flag for debugging (the launcher may want it; the 20 KB per page is a debugging cost, not
  a production one).
- `crates/core/central/src/app.rs`: mount the read routes; an access token is optional, and a missing one
  is not an error.
- `crates/core/central/tests/browser_flow.rs`: filters, pagination, staleness, detail digest.

## Out of scope

- Registering, heartbeating, delisting and the sweeper: M8-006.
- The launcher screen that renders these pages: M8-007.
- The in-game browser: M7.
- Full-text search, geo lookups, popularity ranking and any "official" tier
  ([services.md §6.4](../services.md#64-anti-spoofing) item 5, open question 7 is Later).
- The 60/min per-IP limit: M8-009.

## Acceptance criteria

- `cargo test -p sixm-central --test browser_flow` seeds 2 000 listings and covers: default page returns
  50 rows in the default order; page 2 differs and does not overlap page 1; each filter narrows the set to
  the seeded count; a row whose heartbeat is 91 s old is absent while an 89 s one is present; a revoked
  license's row is absent (services.md §6 row 14).
- `cargo test -p sixm-central browser::tests::listing_encoding_is_at_most_230_bytes` encodes a worst-case
  listing (64-byte name, 64-byte address, 8-byte region, 32 bytes of tags) and asserts ≤ 230 bytes, which
  is the number [services.md §7](../services.md#7-server-browser-api) multiplies by 2 000.
- `cargo test -p sixm-central browser::tests::detail_is_empty_when_digest_matches` and
  `::detail_returned_when_digest_differs` pin the conditional-detail behaviour, including the case where
  no digest is sent.
- `cargo test -p sixm-central browser::tests::no_private_field_in_response` stores sentinel values in
  `operator_email`, `license_id`, `observed_ip` and the retry counters, then asserts no sentinel appears in
  the serialised page or detail — the privacy rule of
  [services.md §7](../services.md#7-server-browser-api) last bullet.
- `cargo test -p sixm-central browser::tests::unlicensed_absent` proves a server without an active
  certificate never appears, the list-side half of the M8 exit criterion.
- A recorded run of 500 simulated browsers at 2/min reports p99 < 100 ms (services.md §6 row 14 load
  column); the driver is the one M8-010 builds.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- Resolved: the QUIC certificate is self-signed with the identity key itself
  ([security.md §7.3](../security.md#73-transport), services.md §6.1). The client derives the
  fingerprint locally from the listing's public key; no extra field, and the 230-byte arithmetic
  stands. The console line printing that fingerprint is M8-014's, with its test.
- Moderation: a listing flagged by M8-023 is absent from browse (services.md §6.4 item 8); this
  issue's `listed`-and-fresh filter gains a `moderation = ok` condition when M8-023 lands its
  column. Field whitelist unchanged (moderation state is never serialised).
- Open question: the `info` document is written by the heartbeat handler (M8-006) but read here; the 1 KiB
  cap must be enforced at write and re-checked at read, or a row written by an older build can exceed it.
- Pagination is offset-based because the plan says "page 50 per page (initial)"; a listing that appears
  between two pages can be seen twice. Acceptable at 2 000 rows; recorded so nobody later assumes a
  cursor.
- Related: [services.md §7](../services.md#7-server-browser-api),
  [launcher.md §5](../launcher.md#5-work-order) row 18.
