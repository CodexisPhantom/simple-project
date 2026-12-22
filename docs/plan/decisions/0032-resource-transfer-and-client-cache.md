# ADR-0032: Client packages transfer at join, verified before use

## Status
Accepted

## Context
A client-side resource cannot start from the server's disk. No M6 issue owned sending client
scripts and UI files to the client at join: M6-003, M6-004 and M6-026 pointed at "M8", which has
no such issue, while [security.md](../security.md) already named `sixm-resources::fetch`
("download over `sixm-net` streams", §1) and a client-side hash check at join (§4 flow D). The M6
exit needs client scripts running in game, which is impossible without the transfer. The client is
never trusted and runs server-provided code ([ADR-0007](0007-security.md)), so the transfer —
not the script sandbox alone — is a security boundary.

## Decision
In M6 (issue M6-027, design in [scripting.md](../scripting.md#46-sending-client-packages-to-the-client-at-join)):

- The server advertises, at join, per started resource: name, version, package digest, signature
  when present, effective client capabilities, and the client file list only (`shared_scripts`,
  `client_scripts`, `files`, the page and the manifest — never `server_scripts`), each file with size
  and SHA-256. The files the client does not get appear as the hash of their entry, so it checks its
  part against the signed digest.
- The client fetches missing/changed files over reliable `sixm-net` streams into a staging
  directory, verifies every file's SHA-256 (and the signature at the tier a local trust store
  supports), and promotes the package to a content-addressed cache by one atomic rename. Nothing
  partially verified is ever run.
- Caps are client-enforced protocol constants (32 MiB per file, 512 files and 64 MiB per package,
  256 MiB advertised per server, 512 MiB cache), checked on the advertisement before any byte
  moves. Resume is at file granularity by byte offset within a matching staging header; a
  completed-file hash mismatch deletes the package, starts neither it nor its dependents, and
  surfaces the reason — no retry loop.
- Cached packages are re-hashed before their client scripts start; the cache evicts whole
  packages LRU-first above its cap and never evicts a package in the current session.

## Consequences
- `sixm-resources` gains `fetch.rs` (client) and the cache index/eviction in `store.rs`; the wire
  shapes are `sixm-proto` messages on reliable streams (networking owner's classes, requested).
- Signature trust is tiered: a publisher key from the client's local trust store, or named by the
  statement the server signs for each package under its pinned identity key, must verify; with no
  trust source for the resource the client accepts an authenticated server's digest (operator
  trust was checked server-side by M6-026 before advertisement) and logs the tier. Developer mode
  is digest-only, with a warning.
- Download cost lands at join, off the tick thread; a server over the advertised-total cap loses
  its excess resources on that client, visibly, rather than stalling the join.

## Alternatives rejected
- Download in M8 or from a central content source: leaves M6 without client scripts in game and
  points the client at a second trust root for no v1 gain.
- Sending the whole `.sixm` archive and unpacking client-side: keeps server-only files in transit
  and makes zip-entry attacks part of the client surface; per-file transfer from the signed entry
  list avoids both.
- Running a package whose files verified individually but whose promotion raced a leave/rejoin:
  staging is per-session and promotion is atomic, so there is no window to run.
