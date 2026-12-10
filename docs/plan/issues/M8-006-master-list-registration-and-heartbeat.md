# Master list registration and heartbeat

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: M
- Depends on: M8-004, M3-013
- Budget: none

## Context

One row per license, updated by a signed heartbeat every 30 seconds, delisted after three missed
intervals and swept every 15 seconds ([services.md §6](../services.md#6-master-list-and-heartbeat)).
The numbers are derived there, not guessed: 2 000 servers are 66.7 heartbeats/s and 69 GB/month of
ingress, two orders of magnitude below what one PostgreSQL instance does.

Anti-spoofing is the reason the payload is signed and why `address` is inside the signature
([services.md §6.4](../services.md#64-anti-spoofing)): a listing sends players somewhere, so the
server whose license it is must be the only party able to move that address. The identity key never
reaches the services, so a services compromise cannot forge heartbeats for honest servers.

This issue also carries the enforcement half of [security.md](../security.md) work order row 19
("licence enforcement at the master list"): a server without an active certificate cannot register and
cannot stay listed.

## Scope

- `crates/core/central/migrations/0004_listing.sql`: `listing.server` and the partial index
  `server_listed_heartbeat` as [services.md §3](../services.md#3-accounts-and-sessions) writes them.
- `crates/core/central/src/listing.rs`: `POST /v1/servers` — verify the presented certificate and the
  identity signature, check the license is active and the `public_key` matches `license.server_key`,
  upsert one row per license (idempotent, `server id = license id`), return the handle.
- `crates/core/central/src/listing.rs`: `POST /v1/servers/{id}/heartbeat` — decode the `Heartbeat`
  struct, reject a body over 512 B with `413`, verify the signature over
  `"sixm-heartbeat-v1" || sha256(body)` with the key id from the headers, enforce `sequence >
  last_sequence`, truncate and store the observed source IP, update counts and `last_heartbeat_at`,
  answer `HeartbeatAck { listed, license: LicenseState, next_interval_s, signing_keys }`.
- `crates/core/central/src/listing.rs`: `POST /v1/servers/{id}/delist` (signed, sets `listed = false`
  until the next registration).
- `crates/core/central/src/listing.rs`: the sweeper task, one pass every 15 s, marking rows unlisted
  after 90 s without a heartbeat and recording the metric; started from `app.rs`, never from a request.
- `crates/core/central/tests/listing_flow.rs`: register, three heartbeats, delist, sweep, spoof
  rejection.

## Out of scope

- The browse and detail queries, filters, pagination and the 90-second staleness filter on reads: M8-013.
- Issuing the certificate the registration presents: M8-004.
- The operator-side registration and heartbeat task, retry schedule and dev fallback: M8-014.
- The `listing.server.observed_ip` retention window (7 days) and the IP truncation rules: M8-016.
- Sharding, multi-instance counters: Later ([ADR-0035](../decisions/0035-single-instance-services-v1.md),
  trigger-checked in M9-012); the 20,000-server capacity measurement is M8-010.
- Listing name/tag validation beyond shape (reserved names) and the moderation columns: M8-023
  (services.md §6.1, §6.4 items 7–8); this issue's migration is amended by M8-023's, not rewritten.

## Acceptance criteria

- `cargo test -p sixm-central --test listing_flow` covers: register twice → same `server id`, one row;
  three heartbeats accepted in sequence; delist → `listed = false`; sweep after 91 s of silence →
  unlisted, and the metric counter incremented once (services.md §6 row 13).
- `cargo test -p sixm-central listing::tests::heartbeat_signature_is_over_sha256_body` mutates one byte
  of the body and expects a rejection, and signs the body alone (without the domain prefix) and expects
  a rejection too — the two ways a signer and a verifier usually disagree.
- `cargo test -p sixm-central listing::tests::sequence_regression_refused` replays a captured heartbeat
  and expects a refusal, which is the anti-replay control of
  [services.md §6.4](../services.md#64-anti-spoofing) item 4.
- `cargo test -p sixm-central listing::tests::body_cap_is_512_bytes` sends 513 B and expects `413`; a
  typical eight-tag body of about 320 B is accepted.
- `cargo test -p sixm-central listing::tests::address_is_inside_the_signature` changes the advertised
  address without re-signing and expects a refusal.
- `cargo test -p sixm-central listing::tests::revoked_license_acks_revoked` drives a revocation through
  M8-004 and asserts the next `HeartbeatAck` carries `LicenseState::Revoked`.
- `cargo test -p sixm-central listing::tests::unlicensed_server_cannot_register` covers the
  `security.md` row 19 claim from the services side: no certificate, no row.
- `cargo test -p sixm-central listing::tests::sweep_unlists_after_90s` uses the injected clock of
  [observability.md §5](../observability.md#5-metrics-and-counters) (`Clock` trait) rather than sleeping.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- The 30 s interval, 90 s delisting threshold and 15 s sweep are initial numbers with their derivation
  in [services.md §6.2](../services.md#62-heartbeat); `next_interval_s` in the ack is what makes them
  changeable without a deploy, so the ack field must not be hard-coded on the server side (M8-014).
- Open question: `signing_keys: Option<KeyList>` in the ack duplicates `GET /v1/signing-keys` (M8-015).
  Keep both — the ack saves a round trip for a server that has been offline across a rotation — but the
  encoding of the two must be one function, not two.
- Resolved: the observed-IP mismatch stays a metric only. The counter column was never added and
  the rule's value (delisting on NAT/proxy-shaped traffic) does not justify it; services.md §6.4
  item 3 now says so.
- Resolved (M8-013's open question): the QUIC certificate key **is** the identity key
  ([security.md §7.3](../security.md#73-transport)); the fingerprint derives locally from the
  listing's public key, so no schema field is added here. The console line that prints it is M8-014.
- Related: [ADR-0009](../decisions/0009-server-licensing.md),
  [services.md §12](../services.md#12-what-a-fork-can-and-cannot-bypass) (why a fork cannot appear on
  the list).
