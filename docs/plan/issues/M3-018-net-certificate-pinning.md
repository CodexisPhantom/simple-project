# `sixm-net` certificate pinning and trust-on-first-use

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, type/feature
- Size: S
- Depends on: M3-003, M3-013
- Budget: none

## Context

QUIC means TLS 1.3, so the server is authenticated by its certificate and there is no client certificate
— a client certificate would be the reusable credential D7 removes
([security.md §7.3](../security.md#73-transport)). The trust model is key pinning, and it is decided,
not open: self-signed Ed25519, identity = the SHA-256 fingerprint of the SubjectPublicKeyInfo, shown in
the server console and in `server.toml`, carried in the master-list entry for a listed server,
verified through a `quinn` `ServerCertVerifier`. A direct connect to an address with no pinned
fingerprint uses trust-on-first-use; a **changed** fingerprint on a known server is a hard stop with
both values shown. No CA, no certificate issued by the services, no plaintext mode at all.

Without this issue the server would still connect — `quinn` would refuse an unknown self-signed
certificate by default — but there would be no way to say *which* certificate is expected, and
"connect to anything that presents a key" is the failure mode the plan is built to avoid
([ADR-0007](../decisions/0007-security.md)).

## Scope

- `crates/core/net/src/identity.rs`: the fingerprint computation (SHA-256 over the SubjectPublicKeyInfo,
  32 bytes), the pinned set, the trust-on-first-use record and its comparison result — accepted, new,
  changed, or malformed.
- The `ServerCertVerifier` adapter in `crates/core/net/src/quic.rs`: a thin implementation of the
  `quinn` trait that delegates every decision to `identity.rs`, so `quic.rs` stays the only module that
  names `quinn` types (see Notes).
- The pin store's file form (one line per `(host, port)` with the fingerprint and the first-seen time),
  read and written by the caller; the launcher's UI and its storage location are M5's.
- `crates/core/net/tests/identity.rs`: a self-signed test server with a known key.

## Out of scope

- Generating the server keypair and printing the fingerprint in the server console (M8, and the console
  line arrives with the licensed-mode work; the fingerprint helper is shared).
- The launcher's trust-on-first-use dialog and the pin file location under the launcher's data
  directory (M5-006).
- The master list carrying the fingerprint per listed server (M8-006).
- Revocation, CRLs, certificate lifetimes: none of these exist in this model.

## Acceptance criteria

- Unit test: the fingerprint of a known Ed25519 public key equals a committed constant, and a
  one-byte change to the key changes the fingerprint.
- Integration `crates/core/net/tests/identity.rs`: a self-signed test server connects when its
  fingerprint is pinned, and is refused with the "pinned fingerprint does not match" error when a
  different fingerprint is pinned for the same `(host, port)` (security work order row 9).
- Trust-on-first-use: the first connect to an unknown `(host, port)` reports `new` and the caller
  stores it; the second connect reports `accepted`; a server presenting a different certificate for the
  same `(host, port)` reports `changed` and the connection is refused, with both fingerprints in the
  error (a hard stop, not a warning).
- A malformed certificate (unparseable SPKI) is refused before any comparison and names the parse
  failure.
- No pin means no connection: a verifier with an empty pin set refuses every peer rather than falling
  back to the platform trust store or to "accept any". Asserted by a test that would pass under
  `quinn`'s default verifier but must fail here.
- `cargo test -p sixm-net` and `cargo xtask layering` pass; `grep -rn "rustls::" crates/core` returns
  hits only under `crates/core/net/src/quic.rs` and `identity.rs`.

## Notes / references

- Module-path conflict, reported to the plan owner: [security.md §1](../security.md#1-crates-and-modules)
  names `sixm-net::identity` as an enforcement point, while
  [networking.md §1](../networking.md#1-crates-and-modules) says `quic.rs` is "the only module that
  names quinn types". Both can hold if `identity.rs` carries no `quinn` type and `quic.rs` holds a
  ten-line adapter; that is the shape this issue assumes. If the reviewer prefers a single module,
  everything moves into `quic.rs` and the file grows past the 500-line rule.
- The pinned set is keyed by `(host, port)`, not by server name: SixM has no DNS-based identity, and a
  server that moves address is re-pinned by the user once.
- If M1-006 fails and traffic goes through the launcher relay, the TLS peer becomes the relay and this
  verification moves to an application-layer check
  ([security.md §7](../security.md#7-identity-on-the-wire)). The fingerprint code stays; only its call
  site moves. Do not pre-build that path.
