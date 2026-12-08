# Join tickets for licensed servers

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/security, type/feature, status/provisional
- Size: S
- Depends on: M8-003, M8-004, M3-013
- Budget: none

## Context

The join ticket is the design that keeps the services off the handshake: a 163-byte Ed25519-signed
artifact, valid for 60 seconds, minted only for a server key that has an active license
([services.md §4](../services.md#4-how-a-game-server-validates-a-player),
[security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use)). The three
rejected designs are one line each in the services document; the property they were rejected for is
that a services outage must never stop a running session (CAP, and the doc's property 1).

The gate lives here, in `ticket.rs`: "the license gate lives here" is the plan's own note on the
module. The offline verification of the minted ticket is M3-013's, not this issue's.

## Scope

- `crates/core/central/src/ticket.rs`: `POST /v1/join-tickets` — authenticate the access token
  (`SessionToken::verify` against the services key set), read the requested `server_key`, look up the
  license by `server_key` (active, not expired, not revoked), check `max_players` against the last
  heartbeat when `max_players != 0`, mint a `JoinTicket` with a fresh 16-byte nonce and
  `expires_at = now + 60`, sign it in `signing.rs`.
- `crates/core/central/src/ticket.rs`: the refusals — no license for that key, revoked, expired, over
  the last-known cap, unverified account — each as one static error code with no echoed input.
- `crates/core/central/src/ticket.rs`: one audit log line per refusal (account id, license id, reason),
  never the ticket bytes and never the token.
- `crates/core/central/tests/ticket_flow.rs`: minting gated by license state.

## Out of scope

- Decoding and verifying the ticket on the server, the nonce cache and the admission decision: M3-005
  and M3-013.
- Carrying the ticket in the QUIC `Hello`: [networking.md](../networking.md) owns the field.
- Getting the ticket into the game process and refreshing it on expiry: M8-017.
- The 20/min per-account and 60/min per-IP limits: M8-009.
- Delisting or the heartbeat that feeds the `max_players` check: M8-006.

## Acceptance criteria

- `cargo test -p sixm-central --test ticket_flow` covers the four gates: no license for the requested
  key → refused; revoked license → refused in the same request, before the heartbeat news arrives;
  expired license → refused; `players_online >= max_players` with `max_players != 0` → refused with the
  cap in the body (services.md §6 row 12).
- `cargo test -p sixm-central ticket::tests::ticket_is_163_bytes_and_verifies` decodes the response with
  `sixm_security::token::join_ticket::JoinTicket`, checks the 163-byte length, the 60-second lifetime
  and `JoinTicket::verify(&public_keys, now, server_key)` succeeding for the requested server and
  failing for any other.
- `cargo test -p sixm-central ticket::tests::thousand_mints_have_distinct_nonces` mints 1 000 tickets
  for one server and asserts no repeated nonce, because the nonce is the single-use redemption key.
- `cargo test -p sixm-central ticket::tests::session_token_never_in_response` asserts the response
  carries no session token, no refresh secret and no email.
- The refusal audit line is asserted with a tracing capture:
  `ticket::tests::refusal_is_audited_once` checks one line per refusal with the reason field.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none server-side. The client half of F2 step 2 is the caller's
  problem (M8-017 in the launcher; see the contradiction recorded in the milestone report about
  [services.md §7](../services.md#7-spike-dependencies) expecting an in-game HTTPS call while
  [security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use) puts
  minting in the launcher).
- Open question: the `max_players` precondition uses the *last heartbeat's* player count, which can be
  30 s stale ([services.md §6.2](../services.md#62-heartbeat)). The doc accepts that for joining; it is
  recorded here because it is the one gate whose input is a statistic rather than a row.
- The 60-second lifetime is not a parameter of this issue: it is asserted against the value
  [security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use) fixes, so
  a change needs an edit there first.
- Related: [services.md §4](../services.md#4-how-a-game-server-validates-a-player) (why not online
  introspection or a long-lived token), [ADR-0007](../decisions/0007-security.md).
