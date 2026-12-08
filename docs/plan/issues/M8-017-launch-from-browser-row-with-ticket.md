# Launch from a browser row with a join ticket

- Milestone: M8 — Central services
- Labels: owner/dev-a, area/launcher, area/security, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M5-006, M8-005, M8-007, M8-014
- Budget: none

## Context

The last link between the browser and the game. A row produces the same `ConnectTarget` a typed address
produces ([launcher.md §9.3](../launcher.md#93-direct-connect)), and the credential that travels is a
163-byte join ticket valid for 60 seconds, written into the launch file the launcher already owns
([security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use),
[launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll)).

The design constraint is what must *not* travel: no session token and no refresh token in the launch
payload, because the game process runs remote code the server chose. If the ticket expires before the DLL
connects — a slow layer start, unmeasured per
[security.md](../security.md) open question 4 — the DLL writes `ticket_expired` to the status file and the
launcher mints a second ticket and rewrites the file.

## Scope

- `apps/launcher/src/screens/browser.rs`: the join action — take the selected row, obtain a ticket through
  `ServicesClient::request_join_ticket`, and hand a `ConnectTarget` to the existing launch path.
- `crates/adapters/layers/src/handoff.rs`: extend the launch payload with the ticket (owner-only ACL) and
  keep the nonce, address, launcher version, channel and origin fields of
  [launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll).
- `crates/adapters/layers/src/handoff.rs`: the expiry path — read `ticket_expired` from the status file
  view, mint a new ticket, rewrite the payload, once per connect attempt with a bounded retry.
- `apps/launcher/src/screens.rs`: the transition into Progress, and the error state when the services
  refuse a ticket (revoked license, over cap, no account).
- `crates/adapters/layers/tests/handoff.rs`: payload round trip, freshness, and the two entry points
  producing the same file.
- `crates/adapters/layers/src/status.rs`: the `ticket_expired` field read (the field itself is declared by
  the status-file owner, M5-007).

## Out of scope

- Minting tickets server-side: M8-005.
- The `ServicesClient` transport: M8-014.
- The browser screen itself: M8-007.
- The launch file's read side in the client (`sixm-host` / `sixm-client-core`), including the rename to
  `pending.used.json`: M5-006 owns the mechanism, M3-003 the connection. See Notes: the read side is
  recorded as an open question in launcher.md rather than assumed to exist.
- Developer-mode and direct-connect joins, which must keep working with no account and no ticket: M5-006.
- A launcher relay for the game's QUIC traffic: only if M1-006 fails, and then it is an ADR plus its own
  issue.

## Acceptance criteria

- `cargo test -p sixm-layers --features install --test handoff` asserts that a browser row and a
  `sixm://host:port` URI produce byte-identical payloads apart from the nonce, timestamp and ticket — the
  "same `ConnectTarget` path" claim of [launcher.md](../launcher.md) work order row 20.
- `cargo test -p sixm-layers --test handoff handoff::tests::no_session_token_in_payload` puts sentinel
  values in the session token and the refresh token, builds a payload, and asserts neither string occurs
  in the file or in the diagnostics entry that records the used launch file.
- `cargo test -p sixm-layers --test handoff handoff::tests::ticket_refresh_on_expiry` writes a fixture
  status file with `ticket_expired`, runs the launcher side, and asserts exactly one new ticket was
  requested and the payload was rewritten once, then that a second `ticket_expired` in the same attempt
  stops with an error the user can act on.
- `cargo test -p sixm-layers --test status` still covers the freshness window (120 s), the consumed file
  and the nonce mismatch of M5-006's handoff; this issue adds the ticket field without changing those.
- Manual end-to-end run, recorded in the pull request: sign in, pick a licensed server from the browser,
  join, and reach the game with the server showing the account id from the ticket; then repeat with the
  services stopped between the click and the connect, and confirm the user sees one message naming the
  reason.
- Browsing and joining a developer-mode server by address still work with no account and no ticket:
  manual check, same run.
- `cargo clippy --workspace --all-targets -- -D warnings` green; `unsafe` only in the platform module
  with a `// SAFETY:` comment.

## Notes / references

- Spikes that can change this issue: **M1-006** (outbound networking from the DLL under each layer, R3).
  If the DLL cannot reach the services, [services.md §7](../services.md#7-spike-dependencies) has the
  launcher proxy ticket requests over a loopback IPC channel, which adds a live channel beside the launch
  file and turns the payload's target into the relay address
  ([launcher.md §9.3](../launcher.md#93-direct-connect)). Note the contradiction with
  [security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use), which
  already mints in the launcher and adds "no new IPC surface"; the milestone report records it.
- Open question: the status-file field name and shape for `ticket_expired`. [security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use)
  names the concept; the status-file schema is owned by M5-007 and by
  [observability.md §4](../observability.md), so this issue agrees the field with that owner instead of
  inventing it.
- Open question: launcher.md's §9.2 read side — "consume the launch file, then connect" in the client —
  is recorded there as an open question with no owner. If M5-006 does not implement it, this issue cannot
  prove the end-to-end criterion; the dependency list makes that visible rather than hidden.
- The 60-second ticket lifetime is not extended here. If the measured layer start exceeds it, the answer is
  the refresh loop above, not a longer ticket: revocation visibility within a minute is the property
  ([services.md §4](../services.md#4-how-a-game-server-validates-a-player)).
- Related: [security.md](../security.md) open questions 3 and 4 (ticket handoff mechanics and how long a
  layer start takes, both M5 measurements), [ADR-0011](../decisions/0011-delivery-launcher.md).
