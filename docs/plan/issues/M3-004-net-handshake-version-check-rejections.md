# `sixm-net`: handshake, version check and every rejection path

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, type/feature
- Size: M
- Depends on: M3-001, M3-003, M3-005
- Budget: none

## Context

The handshake is the only place a version is reported readably and the only place a connection can be
refused before it costs anything. [networking.md §3](../networking.md#3-handshake-and-sessions) fixes
the order: QUIC connect with ALPN `sixm/0.1`, then `Hello` on stream 0, then one of `Welcome` or
`Reject` plus a `CONNECTION_CLOSE` with a matching code (`0x10` protocol, `0x11` capacity, `0x12`
build, `0x13` auth, `0x14` banned). Capacity is checked before any world entity exists, so a refused
client costs one handshake and nothing else.

Two documents meet here. [security.md §5](../security.md#5-controls-on-the-data-path) owns what each
gate decides and [networking.md](../networking.md) owns the order — the handshake calls
`try_admit(&Hello, peer)` with a `&dyn AdmissionPolicy` supplied by `sixm-server`, because `sixm-net`
sits below `sixm-security` in the crate order and must not call it
([security.md §1](../security.md#1-crates-and-modules)). This issue is that wiring plus every
rejection path.

The rejection text is user-visible: the launcher shows it and the client log records it, per
[networking.md §11](../networking.md#11-protocol-version-and-compatibility) and
[ADR-0007](../decisions/0007-security.md). A stale `sixm-client.dll` must fail at connect, loudly.

## Scope

- `crates/core/net/src/handshake.rs`: the `Hello`/`Welcome`/`Reject` state machine over stream 0, the
  gate order (ALPN, protocol, bitcode, build, auth, capacity), the reject codes and the readable
  message construction. Adds the §2.4 handshake bounds: a 5 s timeout from connect to complete
  `Hello` (slow-loris peers lose their stub), `Hello` read capped at 0.5 KiB before buffering, exact
  field consumption (trailing bytes reject), and no allocation beyond the fixed stub before admission.
- `crates/core/net/src/session.rs`: the `Session` fields the lifecycle needs (`token_hash`,
  `last_seen_tick`) as used by the handshake, plus the 30 s world-state retention on disconnect; the
  registry and cap decision stay in M3-005.
- `crates/core/net/src/lib.rs`: re-exports.
- `crates/core/net/tests/handshake.rs`: the five reject codes and the mismatch-before-decode rule.
- Server side of the same path: `apps/server/src/main.rs` wiring, and the `warn` log line with
  `session`, `peer` and both version pairs.

## Out of scope

- The admission decision itself (`sixm-security::admission`, dev auth, the 8-player cap): M3-005.
- Certificate pinning and the trust-on-first-use record: M3-018.
- Join/leave broadcast (`PlayerJoined`, `PlayerLeft`), spawn and despawn, rejoin inside the window:
  M4, work order rows 18 and 21.
- Net event and state-bag traffic on the reliable stream: M6.

## Acceptance criteria

- Integration `crates/core/net/tests/handshake.rs` observes all five reject codes with the matching
  `CONNECTION_CLOSE` code, and asserts each refusal closes the connection within one round trip.
- A `Hello` with a bumped `protocol` and a deliberately unparseable tail is rejected with `0x10` and
  the decoder is never entered (a test decoder stub counts zero invocations), proving the version
  decision precedes any `bitcode` decode (networking tests row 5).
- A `Reject` for a version mismatch renders the two-version sentence of
  [networking.md §11](../networking.md#11-protocol-version-and-compatibility) and the same text is
  what the server logs at `warn` with `session`, `peer`, `server_protocol` and `client_protocol`.
- The ninth client against a developer-mode server is refused with `0x11` and the world entity count
  is unchanged before and after the refusal (networking tests row 8).
- A `Welcome` carries `session`, `server_tick`, `tick_hz`, `snapshot_hz`, `n_ped`, `n_vehicle`,
  `interp_delay_ms`, `datagram_cap` and `routing_bucket`, and a client honours the values it receives
  rather than its own defaults (asserted by a test that sets a non-default rate server-side).
- A peer that connects and sends a partial `Hello` then stalls is closed at the 5 s timeout, its stub
  freed, and its per-IP bucket charged (networking §2.4); a `Hello` with trailing bytes after the
  ticket field is rejected `0x10` without entering any later gate.
- Handshake completes within 100 ms at 100 ms RTT, measured in the M3 exit run (M3-024) from the bot
  log: `connect_start` to `welcome_received` minus the modelled one-way delay.
- `cargo test -p sixm-net` and `cargo xtask layering` pass.

## Notes / references

- The `Hello` gate order is a security property, not a style choice: build and auth are checked after
  the version because a version mismatch makes field interpretation unsafe, and capacity is checked
  last so a full server still tells a stale client that it is stale.
- `net.require_same_build` (default `true`) is part of this issue's gate list; the setting lives in
  `apps/server/src/config.rs` (M3-005 owns the config section, this issue owns the check).
- The `0x14` banned code is defined here and produced by nothing in M3; it exists so the code space is
  fixed before M8 adds the ban list. Note it as a known-unused path.
- Open question carried by M1-006: if the client reaches the server through a launcher relay, the TLS
  peer becomes the relay and the fingerprint check moves to the application layer
  ([security.md §7](../security.md#7-identity-on-the-wire)). Nothing in this issue's state machine
  changes, but the `Welcome` path gains one hop of latency.
