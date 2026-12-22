# Session token, join ticket and license certificate formats

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-security, type/feature
- Size: M
- Depends on: M3-013
- Budget: none

## Context

Three fixed-width, signed structures, each shaped by who reads it and why
([security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes)-[§7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use),
[services.md §3.1](../services.md#31-token-format)):

- **Session token**, 115 bytes, 15 minutes: version, `kid`, issued and expiry, account, session chain,
  Ed25519 signature over `bytes[0..51]`. It never reaches a game server (D7) — the launcher holds it.
- **Join ticket**, 163 bytes, 60 seconds, single use: it does not repeat the token's shape, because what
  a game server needs is a proof for *this* server, so it carries a nonce, the account and session, and
  the target server's identity public key. A server verifies it locally against the embedded key set,
  with no per-join round trip, so it keeps accepting players while `auth` is unreachable.
- **License certificate**, 135 bytes: the `max_players` bound and the validity window a server's
  admission reads.

Fixed width is the parsing guarantee: a wrong length is refused before any field is read, and no
decoder allocates. That is why all three are laid out here rather than in the services: the game server
and the launcher must verify with the same code the services sign with, and they must not link a
services crate to do it.

## Scope

- `crates/core/security/src/token.rs`: `SessionToken` encode and verify, `SessionClaims`, the 115-byte
  layout and the 60-second skew allowance from M3-013.
- `crates/core/security/src/ticket.rs`: `JoinTicket` encode and verify, `TicketClaims`, the 163-byte
  layout, the `server_key` binding and the "verified locally" path.
- The license certificate format: 135 bytes, `max_players`, validity window, `kid`; it shares the
  envelope and is consumed by M3-005's admission and by M8-004's issuance.
- `crates/core/security/tests/token_vectors.rs`: the bit-exact fixtures for all three types, committed.
- `crates/core/security/fuzz/fuzz_targets/token_decode.rs` and `ticket_decode.rs`: fuzz targets 1 and 2
  of [security.md §6](../security.md#6-tests), in the crate's nightly workspace.

## Out of scope

- The signing primitive, `KeySet` and `kid` derivation (M3-013).
- Minting: the services mint tokens and tickets (M8-002 to M8-005). This issue encodes, decodes and
  verifies; it does not decide who may have one.
- The nonce cache and the redemption policy (M3-005) and admission (M3-005).
- Ticket delivery to the game process through the launcher's single-use session file
  ([security.md §7.2](../security.md#7-identity-on-the-wire)); that is M5-006's side.

## Acceptance criteria

- Encode and decode of all three types round-trip field for field, and each is exactly its documented
  size in bytes: 115, 163 and 135 (services work order row 2's "bit-exact fixture checked in").
- Truncated and over-long input are refused before any field is read, with the expected length in the
  error; a wrong `version` byte is refused; an unknown `kid` is refused.
- A ticket for another server's key fails verification on this server: the test mints with one
  `server_key` and verifies with another, and asserts the specific error (services tests row 3).
- An expired ticket and an expired session token are refused at the boundary: 59 s past `expires_at`
  is accepted, 61 s is refused, driven by an injected clock.
- Fuzz targets `token_decode` and `ticket_decode` run 60 s per pull request and 300 s on the weekly schedule in CI with no panic;
  both crates live in the separate nightly workspace described in
  [security.md §6](../security.md#6-tests).
- Byte offsets in tests are the offsets of
  [security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes) and
  [§7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use): a test reads each
  field at its documented offset from a committed vector, so a layout change cannot pass silently.
- `cargo test -p sixm-security` and `cargo xtask layering` pass; no services dependency is added to
  `sixm-security`.

## Notes / references

- The license certificate has no module of its own in
  [security.md §1](../security.md#1-crates-and-modules), while
  [services.md §1](../services.md#1-crates-and-modules) puts it in `token/license_certificate.rs`. This
  issue assumes the `token/` split from services.md for the three formats, which is a deliberate
  deviation from security.md's flat `token.rs` + `ticket.rs`. The two documents must be reconciled by
  the owner; the code impact is one file move.
- The ticket names no protocol version on purpose: `protocol` is checked in the `Hello` that carries
  the ticket, so one field has one owner
  ([security.md §7.2](../security.md#7-identity-on-the-wire)).
- Ticket lifetime versus the launcher's start delay is unmeasured (security open question 4); a second
  mint is the designed fallback and needs nothing here.
