# ADR-0034: Per-server ban lists, no global bans in v1

## Status
Accepted. Since [ADR-0041](0041-open-servers.md) "licensed mode" reads "a player with an account".

## Context
`Rejection::Banned` (`0x14`) existed in the handshake with nothing producing it: M3-004 noted
"M8 adds the ban list", but no M8 issue built one, and services.md open question 8 left shared
bans undesigned. A decision is needed on who owns bans and whether they port across servers.
Source: [services.md §4.1](../services.md#41-per-server-ban-list).

## Decision
Bans are per-server lists owned by the server operator, stored on the server machine
(`bans.toml`), and enforced by `sixm_security::admission` after identity, before capacity.
Subject is the `AccountId` in licensed mode, the persisted local id in developer mode; entries
carry reason and optional expiry. Console commands and, once the capability exists, a
`players.ban` script API can manage them. **There is no shared or global ban list in v1.**
The services' only central sanction is disabling an account for abuse of the services
themselves (login and ticket minting stop), which is a ToS action, not a player ban.

## Consequences
- `networking.md`'s `Banned` rejection finally has a producer (M8-020). A banned player is
  refused at connect on that one server and is unaffected everywhere else.
- Operators learn account ids only from their own servers' logs; no account data flows to or
  from a central ban store, so there is nothing to leak, subpoena by the list, or abuse to
  exclude a player platform-wide.
- Ban evasion across servers is accepted in v1 (each operator decides for themselves), as is
  local-id regeneration evasion in developer mode. A shared list may be revisited only by a
  new ADR that designs the appeal process first.
- Scripts ban through the `players.ban` capability ([scripting.md](../scripting.md) §5), separate from
  `players.admin` (kick, routing).

## Alternatives rejected
- Central shared ban list hosted by the services: gives one party (or one compromised admin
  token) platform-wide exclusion with no appeal path, and turns join tickets into cross-server
  tracking data. The abuse it prevents is one operator's problem, solvable locally.
- Ban by display name: names are client-chosen and mutable; a name ban is unenforceable.
- Services-mediated bans (push lists to servers at ticket mint): couples gameplay admission
  to a services round trip and leaks every server's moderation decisions centrally, for no
  enforcement gain over checking the list at the server that owns it.
