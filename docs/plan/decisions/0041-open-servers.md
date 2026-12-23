# ADR-0041: Anybody runs a server, and its operator decides everything about it

## Status
Accepted. Replaces [ADR-0009](0009-server-licensing.md) and D9 of the [context](../../bootstrap/00-context.md).

## Context
A server without a license key from us was limited to 8 players, off the master list, and could not know its players by
their account. So every operator needed our permission, and we could take a server away. The owners do not want that:
anybody deploys a server without asking, and nobody interferes with how it is run.

## Decision
- There are no license keys, certificates or limits of ours. A server makes its own Ed25519 key at the first start
  (`server-identity.toml`), and is known by it.
- The operator sets everything in the config: name, description, region, tags, places (any positive number) and
  whether players need an account (`required`, `optional` or `off`), besides resources, rights and bans.
- A player needs only the address. Every server says what it is at `GET /info.json`, on the TCP port with the number of
  its UDP port, unless its operator turns that off. No central service has a part in that.
- The services give a join ticket for any server key, and put any server on the master list that signs its messages.
  Both are extras: a server without them is complete.

## Consequences
- A world holds 2048 entities, players included, so a larger number of places cannot be filled; the server warns about
  that. What a machine carries is measured in M9.
- We can take a server off **our** list for breaking its rules, and nothing else. Whoever is taken off can come back
  with a new key; a limit of new servers for each address slows that down. The rules are about the list.
- The master list does not check that a server is at the address it names. The launcher compares the key of the list
  with the one of the connection, so players do not end up at a wrong server; an entry can still lead nowhere.
- `/info.json` goes over plain HTTP: a server that anybody can run has no certificate a browser knows. Somebody on the
  way can change it. So nothing in it is trusted: the launcher shows it, and the key in it only says which server a
  ticket is for. A ticket for a wrong key is worth nothing at the right server. The connection itself stays pinned
  ([security.md](../security.md) §7.3).
- With `accounts = "optional"` a banned player can come back as a guest. Who wants bans to hold sets `required`.
- Commercial use needs our agreement by the [license of the code](0040-noncommercial-license.md) alone. No program
  checks it.
- Every server that was on the list before registers again under a new id (migration 0010).

## Alternatives rejected
- License keys for everybody, given out by a website: still our permission, and a service that has to run.
- Only the master list for the information: a server would depend on us to be seen.
- The information over QUIC only: a web page cannot ask for it.
- Only powers of two for the places: nothing in the code needs it.
