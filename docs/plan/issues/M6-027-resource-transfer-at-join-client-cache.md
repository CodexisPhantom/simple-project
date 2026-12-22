# Resource transfer at join: advertisement, fetch, verify and the client cache

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, area/security, area/net, type/feature, status/provisional
- Size: M
- Depends on: M6-003, M6-026, M3-003 (reliable streams; message classes in `sixm-proto` are the networking owner's, see Notes)
- Budget: B1 (transfer runs off the tick thread; join-time only)

## Context

No earlier issue sent client scripts and UI files from server to client: M6-003, M6-004 and
M6-026 said "download: M8", and no M8 issue does it, while the M6 exit (M6-025) needs client
scripts running in game. [security.md](../security.md#1-crates-and-modules) already names
`crates/core/resources/src/fetch.rs` ("download over `sixm-net` streams") and flow D (§4) names
the client-side hash check at join. This issue is that missing step, designed in
[scripting.md](../scripting.md#46-sending-client-packages-to-the-client-at-join) and decided in
[ADR-0032](../decisions/0032-resource-transfer-and-client-cache.md). Without it a real client can
start no downloaded resource, so M6-025's in-game half is impossible.

## Scope

- `crates/core/resources/src/fetch.rs`: the client side — advertisement handling, want-list
  computation against the cache index, reliable-stream receive into
  `cache/staging/<digest>.<session-id>/`, per-file SHA-256 verification, manifest re-validation,
  signature tier check, atomic promotion to `cache/packages/<digest>/`, and the failure reporting
  of §4.6 (package deleted, resource and dependents not started, reason recorded).
- `crates/core/resources/src/store.rs`: the cache itself — `cache/index.toml` (digest → name,
  size, last-used), pre-start re-hash of cached files, and LRU eviction of whole packages above
  the 512 MiB cap (never a package in the current session's advertisement).
- Server side (in `sixm-server`, consumed here): build each started resource's advertisement from
  the client side of the manifest only, serve wanted files on reliable streams with byte-offset
  resume, and enforce the same caps server-side as a backstop.
- Caps as client-enforced constants (§4.6): 32 MiB/file, 512 files/package, 64 MiB/package,
  256 MiB advertised per server, at most 4 concurrent package streams, 30 s no-progress timeout.
  All initial, tune in M6.
- The launcher status surface: a failed package writes resource name + reason where the launcher's
  server profile reads it (security.md flow D) — decided in [launcher.md §8](../launcher.md#8-cef-bundle)
  (status-file `last_error` `{ code, message, resource }`, shown on Home/Diagnostics).

## Out of scope

- The digest, path rules and manifest validation the transfer verifies against: M6-003.
- Signing and the operator (server-side) trust store: M6-026. This issue adds only the
  client-side tiers of §4.6 (local trust store `%LOCALAPPDATA%\SixM\trust\publishers.toml`,
  the server-sent operator policy signed under the pinned server identity key,
  authenticated-server fallback, developer mode).
- The wire message definitions and reliable-stream primitive: M3/`sixm-proto` (networking owner),
  now defined in [networking.md §4.2](../networking.md#42-resource-transfer-at-join) —
  `ResourceAdvertisement` (paginated, per-resource), `ResourceWantList` (with `have` resume
  offsets), the per-file stream header (`ResourceFileHeader`, offset resume), and
  `ResourceTransferFailed`. This issue consumes those classes; it does not redesign the framing.
- Starting the client resource after promotion: M6-004's lifecycle consumes the promoted package.

## Acceptance criteria

- `cargo test -p sixm-resources --test transfer` over loopback: a bot client joins, receives the
  advertisement, fetches only the files missing from an empty cache, promotes, and its client
  script runs; a second join transfers zero bytes (cache hit after re-hash).
- Caps are refused on the advertisement before any byte moves: a fixture advertisement over the
  per-file, per-package or per-server cap fails that package with the cap named, and no stream
  is opened for it.
- A completed file with a flipped byte (hash mismatch) deletes the staged package, starts neither
  it nor its dependents, records expected vs actual digest, and starts an unrelated resource
  normally. A truncated stream resumes by byte offset against a matching staging header and
  completes; a staging header for a different digest is discarded and restarted.
- `server_scripts` never appear in an advertisement or on a stream: asserted by a fixture
  resource with a server-only script whose bytes are nowhere in the transfer log/state.
- Cache eviction: with the cap lowered in test config, the least-recently-used whole package is
  evicted, a package in the current session is never evicted, and a tampered cached file
  (byte flipped on disk) is detected by the pre-start re-hash, deleted, and refetched once.
- Signature tiers: a package signed by a key in the test trust store verifies; a package whose
  publisher key is named by an operator policy signed under the pinned test server key verifies;
  a bad signature under a trusted key-id fails the package; a key-id trusted by neither source
  fails it in licensed mode; with no trust source for the resource, the authenticated-channel
  fallback accepts and logs the tier. Developer mode accepts unsigned with one warning.
- The client tick is untouched: `sixm_client_frame_cost_us` p99 during a transfer stays inside
  B1 (transfer work runs off the client's tick thread, asserted by construction in the test
  harness rather than by timing alone).

## Notes / references

- Spikes that can change this issue: none directly. M3's transport decides stream concurrency
  headroom; the 4-stream and 30 s numbers are initial and move with that measurement.
- The advertisement/fetch message classes belong to `sixm-proto` (networking owner) and are now
  defined in [networking.md §4.2](../networking.md#42-resource-transfer-at-join) with the §4.6
  field lists; per-resource pagination keeps each frame inside the 4 KiB control-frame cap, so
  the per-package manifest-hash fallback recorded here earlier is not needed.
- Resolved: where the failed-package reason lands for the launcher —
  [launcher.md §8](../launcher.md#8-cef-bundle) (status-file `last_error`, shown on Home and in
  Diagnostics). This issue still writes the record in the client cache directory, and the exit
  report (M6-025) must show it there and on the launcher surface.
- Budget mapping: none per-tick. Join latency is bounded by the caps: at the per-package cap and
  a slow link the join waits or the resource fails visibly — it never starts unverified to save
  time (ADR-0007: fail closed).
- As built: the operator's word is one signed statement per package inside the advertisement, not a policy
  file ([security.md](../security.md#10-resource-signing)). The package digest is made from the hashes of
  the entries, so a client that gets a part of a package can check that part against the signature. The
  cache is `crates/core/resources/src/store/cache.rs`, the server side `transfer/offer.rs`.
