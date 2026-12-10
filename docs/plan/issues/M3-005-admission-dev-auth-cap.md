# Admission, dev auth mode and the developer-mode 8-player cap

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, area/sixm-security, area/sixm-server, type/feature
- Size: M
- Depends on: M3-001, M3-010
- Budget: none

## Context

Three documents describe one decision. [networking.md §3](../networking.md#3-handshake-and-sessions)
puts `try_admit` and the capacity arithmetic in `sixm-net`; [security.md](../security.md) puts the
policy in `sixm-security::admission` and the nonce cache in `sixm-security::redemption`;
[services.md](../services.md) puts the three admission modes, the cap and the server's developer-mode
wiring in the same group (its work order rows 1-4 are the M3 "dev auth mode" path). The junction is
explicit in [security.md §1](../security.md#1-crates-and-modules): `sixm-net` sits below
`sixm-security`, so `try_admit` takes a `&dyn AdmissionPolicy` supplied by `sixm-server` and
implemented by `sixm-security::admission`. The handshake owns the order of the checks; security owns
what each check decides. This issue builds that seam and the developer-mode path, and it is the only
issue for this work: admission is not split between crates.

The cap exists because the binary cannot enforce anything (D9, [ADR-0009](../decisions/0009-server-licensing.md)):
without a license key a server runs with at most 8 players, with or without the central services.
`capacity = min(config.max_players, license_limit)`, checked before any world entity is created.
Developer mode also accepts a `dev_name` instead of a token, which is how `sixm-bot`, LAN and offline
development connect.

## Scope

- `crates/core/net/src/session.rs`: `Session`, `SessionRegistry`, `try_admit(&Hello, peer)`, the
  capacity check and the 30 s state retention on disconnect. Also the pre-admission stub registry of
  [networking.md §2.4](../networking.md#24-transport-abuse-limits): half-open stubs (≤ 8 KiB each,
  at most `2 x capacity + 16` total and 8 per source IP, 5 s expiry) and the per-IP connection bucket
  (10/min), both enforced before `try_admit` and freed on admission, rejection or timeout. Stubs are
  not sessions and never count toward capacity.
- `crates/core/net/src/auth.rs`: the `TokenVerifier` trait and `DevAuth` (name accepted only in
  developer mode); the central verifier arrives in M8.
- `crates/core/security/src/admission.rs`: `AdmissionPolicy`, `AdmissionMode` (licensed, developer,
  offline), `PlayerCount`, the limit computation, the refusal reason.
- `crates/core/security/src/redemption.rs`: `RedemptionCache` — seen ticket nonces, sweep at
  `2 x` ticket lifetime, cap 4096, eviction only of expired entries.
- `crates/core/security/src/lib.rs`, `error.rs`, `config.rs`: the modules and the `Limits` fields this
  issue consumes (the skeleton itself is M3-010).
- `apps/server/src/config.rs`: the `[admission]` and `[net]` sections of `server.cfg`, including
  `max_players`, `dev_auth`, `require_same_build`.
- `apps/server/src/admission.rs`: builds the policy from config and passes it into the server.
- `apps/server/src/main.rs`: wiring only.
- Tests: `crates/core/security/tests/admission.rs`, `crates/core/security/tests/rate_buckets.rs` is
  M3-010's, `crates/core/net/tests/admission.rs`.

## Out of scope

- Minting, signing and the byte layout of session tokens, join tickets and license certificates
  (M3-019); the ticket field is carried and its size fixed (M3-001), verification of a real signature
  lands with M3-019.
- License file parsing, `--issue-license`, licensed mode and the services client: M8-004, M8-005 and
  the licensed half of `apps/server/src/license.rs`.
- The `Reject` wire format itself (M3-001) and the handshake state machine (M3-004).
- Per-IP or per-account rate limits on the services: M8-009.

## Acceptance criteria

- Unit test `crates/core/security/tests/admission.rs`: developer mode admits 8 and refuses the 9th
  with the capacity reason; raising `max_players` in config admits the 9th, proving the limit is data
  and not code; the licensed mode's limit comes from the certificate's `max_players` field and not
  from config (a fake certificate with 12 admits 12).
- Unit test: dev auth accepts a `dev_name` in developer mode and refuses the same `Hello` in licensed
  mode with the auth reason; a `Hello` with neither ticket nor name is refused in both modes.
- Unit test: `RedemptionCache` rejects a second presentation of one nonce, sweeps only expired
  entries, and stays bounded under 10 000 inserts with a measured entry count (security work order
  row 4). Replay rejection is also asserted at the transport level once M3-019 provides a signer.
- Integration `crates/core/net/tests/admission.rs`: 9 `sixm-bot` processes against one developer-mode
  server give 8 admitted sessions and one `Reject{code: 0x11}` plus `CONNECTION_CLOSE 0x11`; the world
  entity count is identical before and after the refusal (networking tests row 8).
- Two servers, one with a license-derived limit and one developer-mode, accept and refuse the same
  sequence of joins differently (services tests row 4); both leave the same log line with the
  effective capacity.
- Unit test: 10 000 half-open stubs attempted from one IP never exceed 8 live stubs or the
  `2 x capacity + 16` total; expired stubs are swept; an 11th connection from one IP inside a minute
  is refused at the bucket, and admitted sessions are unaffected by stub pressure.
- `cargo test -p sixm-security -p sixm-net` and `cargo xtask layering` pass; `sixm-net` still depends
  on neither `sixm-security` nor `sixm-server`.

## Notes / references

- Open question 12 of [networking.md](../networking.md#open-questions): whether developer-mode names
  must be unique per server. This issue's behaviour is "not reserved, duplicates allowed"; if M8
  decides otherwise, a name reservation lands in M8 and nothing on the wire changes.
- Resolved in session C: `sixm-security` follows security.md §1 (`key.rs`, `signature.rs`,
  `token.rs`, `ticket.rs`, `rate.rs`), and services.md now uses the same file names, so the two
  documents agree and Scope lists the only module names in the plan.
- `PlayerCount` counts admitted sessions only; a session inside the 30 s retention window after a
  disconnect does not hold a slot, otherwise a reconnect storm could lock a full server out of its
  own players. Stated here because no document says which side of that line retention falls on.
