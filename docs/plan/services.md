# Central services

Own accounts ([D8](../bootstrap/00-context.md)), license keys and developer mode ([D9](../bootstrap/00-context.md)),
the master list and heartbeat, the server browser the launcher reads, offline/LAN mode, and what a fork can
and cannot bypass. Decisions: [ADR-0007](decisions/0007-security.md),
[ADR-0008](decisions/0008-identity.md), [ADR-0009](decisions/0009-server-licensing.md),
[ADR-0016](decisions/0016-base-stack.md). Threat model: [security.md](security.md). Launcher side:
[launcher.md](launcher.md). Milestone M8; the developer-mode path lands in M3.

Two properties drive every choice below:

1. **Gameplay does not depend on the services** once a player is admitted (CAP: a partition must not stop
   a running session). Services are on the join path, never in the tick.
2. **Licensing is enforced where the secrets are**, in the services, not in the GPL binary. The binary-level
   cap is a speed bump; the enforceable part is "who gets a signed admission and who appears on the list".

## 1. Scope and boundaries

In scope:

- Accounts: register, email verification, login, password reset, sessions.
- License keys: issuance, binding to a server identity key, revocation, the license file.
- Admission to a server: short-lived join tickets for licensed servers, local identities in developer mode.
- Master list: server registration, heartbeat, delisting, anti-spoofing.
- Server browser API for the launcher ([launcher.md](launcher.md)) and later the in-game browser (M7).
- Rate limits, abuse controls, secrets handling, retention.

Out of scope:

- Anti-cheat (not in v1, [D7](../bootstrap/00-context.md)).
- Payments, invoicing, a web console for operators. v1 issuance is an operator action through the API with
  a privileged token; a UI comes later.
- Discord and Steam identity ([D14](../bootstrap/00-context.md) Later).
- Any call to the publisher's online services, and any game asset ([R5](../bootstrap/00-context.md)).
  The services store SixM data only: accounts, licenses, listings.

## 2. Service topology

One binary, `sixm-services` (`apps/services/`, a thin `main.rs` over `sixm-central` in
`crates/core/central/`), run as one deployment next to one PostgreSQL database. Inside, four bounded contexts
with their own module tree, their own tables and their own router, mounted by one `axum::Router`:

| Context | Owns | Tables |
|---|---|---|
| `account` | accounts, credentials, verification, password reset | `account.*` |
| `session` | access and refresh tokens, revocation | `session.*` |
| `license` | license keys, certificates, revocation | `license.*` |
| `listing` | master list registration, heartbeat, delisting, browse queries | `listing.*` |

They share one process, one connection pool and one key set, and call each other through plain Rust
functions, never over HTTP. Splitting one of them into its own deployment later is a config change plus a
move of its tables, which is why the schema is per-context instead of per-table.

```mermaid
flowchart LR
    subgraph clients [Players and operators]
        LA[Launcher]
        GS[Licensed game server]
        DS[Developer-mode server]
    end
    subgraph svc [sixm-services]
        AC[account]
        SE[session]
        LI[license]
        LS[listing]
        DB[(PostgreSQL)]
    end
    LA -->|HTTPS| AC
    LA -->|HTTPS: sessions, join ticket| SE
    LA -->|HTTPS: server list| LS
    GS -->|HTTPS heartbeat| LS
    GS -->|HTTPS certificate| LI
    DS -.->|no services| DS
    AC --> DB
    SE --> DB
    LI --> DB
    LS --> DB
    GS -.->|offline verify| GS
```

`DS` never talks to the services ([D9](../bootstrap/00-context.md)). `GS` verifies players offline with keys
embedded in the release; only issuance, registration and heartbeat cross the network.

### 2.1 Framework and database: proposals for owner review

Both rows are proposed, not decided. They are recorded as proposals because
[ADR-0016](decisions/0016-base-stack.md) fixes the client/server stack, not the services stack.

**HTTP framework: `axum`.**

| Candidate | For | Against |
|---|---|---|
| `axum` (proposed) | runs on the tokio runtime the repo already standardises on (D16); `tower` middleware gives rate limiting, timeouts and tracing in one place; typed extractors keep handlers short; small dependency surface | younger than actix-web; extractor ordering is a frequent source of confusion |
| `actix-web` | mature, fast, batteries included | brings its own actor runtime next to tokio: two runtimes in the repo (KISS) |
| `poem` | pleasant API | smaller ecosystem, fewer middleware building blocks |
| `salvo` | many built-in features | same objection as actix-web: features we would not use |
| raw `hyper` | fewest dependencies | we would hand-write routing, extraction and error mapping: effort with no payoff |

Chosen: `axum`. Rationale: one async runtime in the workspace, middleware from `tower` covers the rate-limit
and abuse controls of §8 without a bespoke layer, and the handler signatures stay readable enough for a
two-person team. Rejected alternatives are one line each above.

**Database: PostgreSQL through `sqlx`.**

| Candidate | For | Against |
|---|---|---|
| PostgreSQL + `sqlx` (proposed) | real transactions and row locks for refresh rotation and ticket issuance; `sqlx::migrate!` keeps the schema in the repo; async, so it fits tokio; compile-time query checking available offline via `cargo sqlx prepare` | an operator must run a database; two more processes in dev |
| SQLite + `sqlx` | zero-ops dev and single-instance deploys | one writer, no row-level locking for refresh rotation under load, WAL on network storage is a footgun |
| MySQL + `sqlx` | fine engine | no advantage here, smaller ecosystem of Rust tooling |
| Embedded KV (`redb`, `sled`) | no process | we would rebuild indexes and secondary queries by hand (YAGNI inverted: more work, fewer guarantees) |
| `sea-orm` over PostgreSQL | migrations and entities generated | heavier abstraction over SQL; hiding the SQL hurts the one place where correctness matters most |

Chosen: PostgreSQL 16 + `sqlx` 0.8 (versions pinned in `[workspace.dependencies]`, rule 7), TLS by
`rustls`. Refresh-token rotation uses `SELECT ... FOR UPDATE`; that is the deciding capability.

Other proposed dependencies, each behind one module: `reqwest` (rustls; the `services.rs` client and the email provider's HTTPS API in `mail.rs`),
`argon2` (credentials), `ed25519-dalek` (signatures), `bitcode` (the wire
structs, pinned like D16), `uuid`, `time` or `chrono`. All marked proposals for the same reason.

## 3. Accounts and sessions

An account is an email plus a password, nothing else ([ADR-0008](decisions/0008-identity.md)). The display
name is a field on the account, not an identifier: identity is the 16-byte `AccountId`, so a name collision
is a cosmetic problem, not a security one.

**Password hashing: argon2id, m = 64 MiB, t = 3, p = 1** (initial, measure and tune in M8 step 7). This is
RFC 9106's second recommended option, chosen over the first (p = 4) because parallelism buys an attacker the
same factor it buys us while multiplying our per-hash memory by four in the worst case. Cost estimate: one
verification holds 64 MiB and takes roughly 40–60 ms on one modern server core (initial, measured in M8 step
7). Concurrency is bounded by a semaphore of `2 × cores`, so a 4-core instance peaks at 8 × 64 MiB = 512 MiB
and sustains at most 8 / 0.05 s = 160 verifications/s in theory, far above the 67/s the whole master list
heartbeat needs. The PHC string is self-describing, so raising the parameters later re-hashes on the next
successful login; no migration script is needed.

**Session token lifetime: 15 minutes** (initial, tune in M8). Derivation: the token is a bearer credential
that lives in the launcher's memory; a 15-minute window caps the value of a
stolen token at 15 minutes while keeping refresh traffic at one request per 10 minutes per player (refresh at
5 minutes remaining). **Refresh token: 30 days, rotated on every use, reuse detected**: a rotated refresh
token that is presented again revokes the whole session chain, which is the standard theft signal.

### 3.1 Token format

Four signed artifacts and two random secrets. All signatures are **Ed25519** over the payload bytes; the
layout is fixed-width, little-endian, one version byte first, so parsing allocates nothing and a malformed
length is rejected before any field is read. Rationale for Ed25519 over ECDSA P-256: 64-byte signatures, no
per-signature nonce to get wrong, one parameter set to agree on, and verification fast enough to run on every
join (networking.md owns the handshake budget).

| Artifact | Layout | Bytes | Lifetime | Held by |
|---|---|---|---|---|
| Session (access) token | v1, kid u16, issued u64, expires u64, account u128, session u128 + 64-byte signature | 51 + 64 = **115** | 15 min | launcher |
| Join ticket | v1, kid u16, issued u64, expires u64, nonce 16, account 16, session 16, server key 32 + 64 | 99 + 64 = **163** | 60 s | launcher, then the launch file, the game process and the game server |
| License certificate | v1, kid u16, license id 16, server key 32, issued u64, expires u64, max_players u32 + 64 | 71 + 64 = **135** | 1 year (initial) | server operator, on disk |
| Refresh token | random 32 bytes; the database stores SHA-256 of it | 32 | 30 days | launcher |
| Email verification / reset secret | random 32 bytes; the database stores SHA-256 of it | 32 | 24 h / 30 min | the user's mailbox |

115 bytes is 154 characters in unpadded base64url, which is what crosses HTTP headers; over QUIC the ticket
travels as raw bytes. `kid` (key id) lets a release carry several public keys during rotation (§3.3).

The session token **never reaches a game server or the game process**. It authenticates the player to the
services, and only the launcher holds it. The game process receives one join ticket and asks the launcher for
another if it needs one. §4 explains why the server gets a join ticket instead.

### 3.2 Three kinds of admission, one decision point

| Mode | Who may join | Cap | Needs services |
|---|---|---|---|
| Licensed | players with a join ticket minted for this server's key | license `max_players`, 0 = uncapped | at join time only |
| Developer | players with a developer-mode identity, or local identity | **8** | no |
| Offline/LAN | local identity, same as developer | **8** | no |

The decision lives in `sixm_security::admission` and is called by `sixm-server` for every join, so it is
testable without a game or a network. `sixm-server` is still the process that enforces it, exactly as
[D9](../bootstrap/00-context.md) requires.

### 3.3 Keys, rotation and what is embedded

The services sign with an Ed25519 key identified by a `u16` key id. Each SixM release embeds the current
public keys (`kid 1` at v1) in `sixm-security::key`, so verification works offline forever. Rotation: publish
the new key under a new `kid`, keep the old key in the set until the longest artifact it signed has expired
(1 day covers the 15-minute token and the 1-year certificate for new issuance only — old certificates stay
valid until their own expiry), then retire it (overlap: open question 11). `GET /v1/signing-keys` exists so a server or launcher that has
been offline across a rotation can refresh without a release.

## 4. How a game server validates a player

Three designs were on the table.

| Design | Join cost | Fails how | Licensing |
|---|---|---|---|
| Online introspection: the server asks the services about each player at join | one round trip per join, on the join path | services down means no joins (violates property 1) | services can refuse |
| Offline check of the long-lived session token | none | revocation only after expiry; the token names no server, so any licensed server accepts any player's token | services issue tokens to players, not to servers: no license gate |
| **Offline check of a per-server, short-lived join ticket** (chosen) | one round trip **when the ticket is requested**, before the handshake | ticket expires in 60 s, so revocation is visible within a minute | the services only mint tickets whose `server key` field matches an active license |

The chosen design puts the services round trip where it can be refused — at ticket issue — and keeps it off
the handshake. It also means the game server never holds a long-lived player credential, which satisfies
"secrets never reach the client" ([D7](../bootstrap/00-context.md)) from the other side: the secret the server
does receive is single-use and expires in a minute.

The ticket binds `account_id`, `session_id`, a 16-byte `nonce` and the target server's public key. The server
verifies it with the embedded key set, checks `server key == its own identity key`, checks expiry against its
own clock (60 s of skew allowed, initial), and keeps a nonce set of issued tickets for one ticket lifetime to
make each one single-use. Nothing about the player's session, password or email is on the wire.

A licensed server that has been delisted or revoked keeps verifying tickets it already accepted; it stops
being able to *get* new ones within the ticket lifetime of the last mint.

The credential travels in the `Hello` field `ticket_len` + `ticket` of [networking.md](networking.md): the join
ticket (163 B) in licensed mode, absent in developer mode, where `dev_name` names the player.

## 5. License keys

Three separate objects, deliberately not conflated:

1. **License key** — a 32-byte random secret, shown once to the operator, stored as SHA-256. It authorises
   requests about *that* license: fetch a certificate, rotate the bound key. It is never used to sign
   anything and never leaves the operator's machine after issuance.
2. **Server identity key** — an Ed25519 keypair **generated on the server machine**, private key never
   transmitted. Its public half is what a certificate binds and what signs heartbeats.
3. **License certificate** — the services' signature over `license id, server key, validity, max_players`.
   Public data. This is what the server presents as proof of license, and what makes "only licensed servers
   validate central sessions" mechanical.

Generating the identity keypair locally is the point: the services never hold a secret that can impersonate
a server, so a services compromise cannot forge heartbeats for honest servers.

The glossary in [README.md](README.md) calls the license key "the key that lifts developer mode and lists a
server". This document is more precise, and the glossary should follow it: the key authorises certificate
requests, the certificate is what lifts developer mode and lists the server, and neither of them signs a
heartbeat — the identity key does.

**Issuance.** An administrator creates a license over the operator API (v1: manual, by the project owner;
the gating policy is open question 4), receiving a license key. On the server machine,
`sixm-server --issue-license` generates the identity keypair, calls
`POST /v1/licenses/certificates` with the license key and the public key, and writes
`sixm-license.toml` (mode 0600 on Unix, owner-only ACL on Windows). Two public keys per license are allowed
at once during rotation.

**Revocation** sets `license.status = revoked` with a reason. Effects, in order of speed: (a) no new join
tickets are minted for that key — immediate; (b) the next heartbeat returns `revoked`, the server delists
itself, stops appearing in the browser and drops to developer mode for new joins — within one heartbeat
interval, 30 s; (c) already-connected players stay. That last choice is deliberate (property 1) and is the
one place where "revoked" is not "disconnected"; the server refuses new joins instead, and §6.5 explains the
count-down to the cap. It needs the owner's confirmation (open question 5).

**Operator loss of the identity keypair** means generating a new one and requesting a new certificate with the
same license key; the old public key stops being accepted at the next heartbeat. No grace window: a rotation
is an operator action, taken on purpose.

**Developer mode** is the absence of a valid certificate: no `sixm-license.toml`, an expired one, or one that
fails verification against the embedded key set. The server logs the reason it is in developer mode, never
"guesses" a license, and caps at 8 players. The cap is a single constant in `sixm_security::admission`, and
the server refuses the ninth join with a message the client shows verbatim.

D9 accepts that the GPL lets a fork delete the constant. §12 states plainly what remains enforceable.

## 6. Master list and heartbeat

### 6.1 Registration

`POST /v1/servers` with the license certificate, the server's public key, name, address, region, tick rate,
protocol version and tags, signed by the identity key. The master list verifies the certificate and signature,
checks the license is active, and stores one row per license. Registration is idempotent: repeating it
updates the row and returns the same `server id` (= license id).

### 6.2 Heartbeat

`POST /v1/servers/{id}/heartbeat`, one per 30 s (initial, tune in M8/M9). Derivation: the browser may show a
player count up to one interval stale (30 s), delisting needs three intervals to avoid flapping on a single
lost packet (90 s), and the sweep runs every 15 s so an unlisted server disappears from the browser within
90 + 15 s = 105 s worst case.

Message, `bitcode`-encoded body, signed as `"sixm-heartbeat-v1" || sha256(body)` with the identity key, key id
and signature in headers:

```rust
pub struct Heartbeat {
    pub server_id: ServerId,      // 16 B
    pub sequence: u64,            // 8 B, monotonic per process; a repeat is dropped
    pub sent_unix: i64,           // 8 B
    pub players_online: u16,      // 2 B
    pub max_players: u16,         // 2 B
    pub tick_rate: u8,            // 1 B
    pub protocol_version: u16,    // 2 B
    pub address: String,          // 1 + up to 64 B, e.g. "203.0.113.7:30120" or "[2001:db8::1]:30120"
    pub region: String,           // 1 + up to 16 B, an operator-chosen free string, shown in the browser
    pub tags: Vec<String>,        // 1 + up to 8 x (1 + 16) B
    pub info_digest: [u8; 16],    // hash of the info document, so the browser can cache the detail call
}
```

Fixed fields 39 B; with a typical 20-byte address, an 8-byte region, no tags and only the digest: **≈ 85 B of
payload**, about 320 B with eight tags. Budget 512 B as the cap and reject longer (`413`).

Arithmetic at 2 000 listed servers, the initial target:

- 2 000 / 30 s = **66.7 heartbeats/s**; one signed body of 320 B plus ~80 B of HTTP/2 headers and framing on a
  keep-alive connection ≈ 400 B per request → 26.7 KB/s ≈ **2.3 GB/day ≈ 69 GB/month** of ingress.
- Database: 66.7 single-row `UPDATE`s/s against a table of 2 000 rows, indexed on
  `last_heartbeat_at`. That is two orders of magnitude away from what one PostgreSQL instance handles, so the
  heartbeat is nowhere near the first bottleneck; verification (one Ed25519 verify ≈ tens of microseconds) is
  likewise far below the `2 × cores` line.
- At 20 000 servers the same figures scale linearly (667/s, 690 GB/month, 0.67 MB/s) and still fit. Beyond
  that, sweep-and-host sharding is M9 work (open question 6).

The response is a small `bitcode` `HeartbeatAck { listed: bool, license: LicenseState, next_interval_s: u16,
signing_keys: Option<KeyList> }`, so revocation and interval changes reach the server without a deploy.

### 6.3 Delisting

- Automatic: no heartbeat for 90 s (three intervals) → `listed = false` by the sweeper. The browser filters
  on `last_heartbeat_at > now - 90 s` anyway, so the sweeper only tidies the table and the metric.
- Operator: `POST /v1/servers/{id}/delist`, signed, clears `listed` until the next registration.
- Revocation: as in §5, the heartbeat ack carries `LicenseState::Revoked` and the server delists itself.

### 6.4 Anti-spoofing

A listing is worth spoofing because the browser sends players to an address. Controls:

1. Registration and heartbeats are signed by the identity key, and a heartbeat signed by any other key is
   rejected: `server_id` is bound to `public_key` in the row.
2. The advertised address is inside the signed payload, so an attacker cannot move an honest server's players
   elsewhere. Only the license holder can change its own address, and abuse is a revocation decision, not a
   parser problem.
3. The observed source IP is recorded next to the advertised address. A mismatch is not an error (NAT, proxy,
   relay) but it is counted per server and surfaced in the abuse metric; a server whose advertised address
   never matches its source and never answers a probe is delisted after three sightings (initial).
4. `sequence` must move forward, so a captured heartbeat cannot be replayed to fake a live server.
5. Name and region are the operator's own strings; the browser marks nothing as "official". There is no
   verified-name tier in v1 (open question 7).

The launcher trusts listings because it reaches the services over TLS with a pinned public key set; it does
not need a per-listing signature (`launcher.md`).

### 6.5 Developer-mode and revoked servers on the list

Neither appears: a developer-mode server cannot register (no certificate), and a revoked one is delisted at
the next heartbeat. A revoked server that still has more than 8 players connected keeps them, refuses new
joins (§5), and the count-down to the cap is the operator's problem to manage; the server logs the numbers.

## 7. Server browser API

The launcher reads the browser ([launcher.md](launcher.md)); the in-game browser (M7) shows the page the
launcher already fetched, because no services call leaves the game process ([security.md](security.md) §7.2).
Full endpoint list in the implementation plan, part 3. Semantics:

- `GET /v1/servers` returns a page of listings, 50 per page (initial): filter by region, tag, protocol
  version, and a substring match on name; sort by players online or by name. **Only servers whose heartbeat
  is younger than 90 s and whose license is active.**
- `GET /v1/servers/{id}` returns the detail document (the `info` JSON the server publishes, capped at 1 KiB)
  only when the `info_digest` in the last heartbeat matches the `?digest=` the client sends, so a client that
  already caches the detail transfers nothing.
- Size: one listing encodes in ≤ 230 B (id 16 + name 64 + address 64 + region 8 + two counts 4 + protocol
  2 + tags 32 + last seen 8 + public key 32). 2 000 listings are 460 KB, so a 50-entry page is ≈ 11.5 KB of
  `bitcode`, 12 KB with framing (≈ 20 KB as JSON if the launcher wants JSON for debugging). 500 launchers
  polling every 30 s is 16.7 requests/s × 12 KB = 200 KB/s ≈ 17 GB/day ≈ 530 GB/month (initial).
- Field visibility is a privacy decision: a listing exposes name, address, region, tags, counts, protocol
  version and the server's **public** key. It never exposes the operator's email, the license id, the source
  IP, or the retry/abuse counters.

## 8. Rate limits and abuse controls

Everything below is initial and tuned in M8 step 15. Numbers are per instance, in memory, keyed by
`(route, key)` with a token bucket; per-account keys come from the token, per-IP keys from the socket peer,
using `X-Forwarded-For` only when a trusted proxy is configured (spoofing it otherwise is a free bypass).

| Route | Limit | Why this number |
|---|---|---|
| `POST /v1/accounts` | 3/h and 10/day per IP | a human registers once; ten per day per address covers a shared household or office |
| `POST /v1/accounts/verify` | 10/h per IP | the secret is 32 random bytes; rate limiting is for the mail loop, not the guessing |
| `POST /v1/sessions` | 5 per 15 min per account, 30/h per IP | 5 covers typos; the account lock is what stops guessing, the IP limit stops spraying |
| `POST /v1/sessions/refresh` | 60/h per session | 6/h is the nominal rate at a 10-minute refresh; 60 is headroom for restarts |
| `POST /v1/sessions/revoke` | 30/h per account | idempotent, listed in the launcher's session panel |
| `POST /v1/accounts/password-resets` | 3/h per account, 10/h per IP | each one sends mail; the account limit is the anti-harassment control |
| `POST /v1/join-tickets` | 20/min per account, 60/min per IP | joining and retrying costs a handful; 20 covers a server-restart loop |
| `POST /v1/servers` | 10/h per license | registration is a restart-time action |
| `POST /v1/servers/{id}/heartbeat` | 6/min per server | nominal is 2/min, three times headroom for a clock-skewed or restarted process |
| `GET /v1/servers*` | 60/min per IP | two per second is faster than any UI refresh |
| every route | 300/min per IP, plus the argon2 semaphore of 2 × cores | the global backstop; the semaphore is what actually stops a hash-flooding login storm |

Responses: `429` with `Retry-After`, never a silent drop. Counters are per instance; a multi-instance
deployment must move them to a shared store (open question 6). Additional controls: account lock after 10
consecutive failures (15 min, exponential to 24 h), the login response is identical for "no such account" and
"wrong password" (and takes the same time: hash a dummy when the account is missing), uniform error bodies,
request body caps (1 KiB on auth routes, 4 KiB on heartbeat), and all auth responses carry
`Cache-Control: no-store`.

## 9. Secrets and client exposure

[D7](../bootstrap/00-context.md): secrets never reach the client. Concretely, what each party may hold:

| Secret | Services | Server operator | Launcher / client |
|---|---|---|---|
| Argon2id password hash | yes | no | no |
| Refresh token (hashed) | yes | no | the plaintext, for its own session |
| Services Ed25519 signing key | **only here** | no | never (public keys only) |
| License key secret | hash only | yes, shown once | no |
| Server identity private key | never | yes, on disk | no |
| Join ticket | no (mints it) | receives it as a bearer artifact | the launcher requests it; the launch file carries it to the game process |
| Player session token | mints it | **never sees it** | the launcher holds its own; never the game process |

Rules that follow: no endpoint returns another account's data; the license key is displayed exactly once and
stored as a hash; tokens and emails never appear in logs (the `tracing` layer redacts the `Authorization`
header and the `token` field by name, and a test asserts it); error bodies are static strings with no echoed
input; resource signing keys are the server's, unrelated to these keys ([scripting.md](scripting.md)).

## 10. Data retention and privacy

Initial, tune in M8 step 17. The services hold no game data and no publisher data ([R5](../bootstrap/00-context.md)).

| Data | Retention | Note |
|---|---|---|
| Email, password hash, display name | while the account exists | needed for login and reset |
| Verification and reset secrets | deleted on use, else 24 h / 30 min | hashed at rest |
| Refresh token hash | until rotation or the 30-day expiry | the chain is revoked on reuse |
| Access token | never stored | self-contained |
| Client IP on a session | truncated to /24 (IPv4) or /64 (IPv6) at write, nulled after 30 days | abuse attribution without a full address trail |
| Heartbeat source IP | truncated, 7 days | delisting is driven by `last_heartbeat_at`, not history |
| Heartbeat history | not stored | one row per server, overwritten |
| Account deletion | `DELETE /v1/account`: soft-delete for 30 days, then hard delete with cascade | so a mistaken deletion is recoverable |
| Server metrics and logs | 30 days | operational, not personal |
| Email sent through the provider | the provider's retention, set to its minimum | the address and message body leave our servers; the provider is a data processor, named on the privacy page |

No third-party analytics, no ad identifiers, no fingerprinting; the launcher ([launcher.md](launcher.md))
sends nothing the services did not ask for. A data export and a privacy page are release-blocking paperwork,
not code, and are tracked outside this document.

## 11. Offline and LAN mode

`sixm-server` runs with `[services] enabled = false` (the default in the developer profile): no registration,
no heartbeat, no tickets. Combined with `[admission] mode = "developer"` (M3, dev auth mode) nothing leaves
the machine.

- Identity: the server assigns a random 16-byte local id per player and, if the operator sets
  `[admission] join_secret`, requires the client to present it so a LAN server is not open to the street.
- Persistence: local ids are stored in the client's config dir so a player keeps their progress on that
  server across sessions. They are not authenticated beyond the shared secret, and the client can regenerate
  one. Acceptable because a developer-mode server is not on the master list and its data is the operator's own
  problem (open question 10 asks whether the owner wants them signed with the server's identity key instead;
  that would make them unforgeable but still local).
- Cap: still 8, still enforced (§3.2).
- Consequences stated in the server log and the launcher: no central accounts, no browser listing, no
  cross-server identity.

Transition when the services come back: a licensed server restarts into licensed mode, or sends its first
heartbeat and gets listed within one interval. Nothing is migrated; nothing was stored centrally.

## 12. What a fork can and cannot bypass

The binary is GPL ([ADR-0004](decisions/0004-license.md), [ADR-0009](decisions/0009-server-licensing.md)), so
this is a description, not a defence.

**A fork can:**

- Remove or raise the 8-player cap. It is one constant in `sixm_security::admission`.
- Run without the services entirely, and implement its own accounts, its own master list and its own browser;
  the crate boundary (`sixm-security::services`) is where its code would go.
- Run unlisted with any number of players, and patch its client to ignore its own lack of a ticket.
- Reuse SixM resources, the scripting API and the netcode, since all of it is free software.

**A fork cannot:**

- **Appear on the SixM master list.** Registration and heartbeat need a services-signed certificate for a
  public key the master list knows; a fork has no certificate, so the API has nothing to accept. Its own list
  is its own.
- **Validate central sessions.** A join ticket is only minted when the requested server key matches an active
  license. Without one, the services refuse, and a self-signed ticket fails verification against the embedded
  key set in every unmodified client.
- **Forge tokens or certificates.** Those need the services' Ed25519 private keys, which never leave the
  services (`sixm-security::key` on the other side of the process holds public keys only).
- **Impersonate a listed server.** Heartbeats and registrations are signed by the identity key bound to the
  license, and the advertised address is inside the signature (§6.4).
- **Keep a revoked license working.** Tickets stop within a minute and the listing within a heartbeat.

**A licensed operator can** run a patched binary: a certificate names a public key, not a binary hash, and
checking the binary would not survive GPL freedoms either. The remedy is revocation, not verification. This
is the accepted residual risk of [ADR-0009](decisions/0009-server-licensing.md) and it is written here so it
is not rediscovered as a surprise.

## Implementation plan

### 1. Crates and modules

The services logic lives in the core crate `sixm-central` (`crates/core/central/`,
[ADR-0024](decisions/0024-central-services-crate.md)); `apps/services/` is a thin `main.rs` that reads config and
runs `sixm_central::build_router`. The token formats, the admission decision and the services client live in
`sixm-security`, where §5.2 already puts tokens, with the module names [security.md](security.md) §1 defines.
The tree below shows both crates: everything except `apps/services/src/main.rs` sits in `sixm-central` under
`crates/core/central/src/`.

```text
crates/core/central/
  Cargo.toml                 workspace deps only (rule 7)
  src/
    lib.rs                   crate doc (four headings) + mod lines + pub use of the router builder
    config.rs                Config struct with documented defaults and byte sizes
    error.rs                 Error (thiserror) + pub type Result<T>
    app.rs                   AppState (pool, keys, clock, limiters) and build_router()
    db.rs                    PgPool construction, pool sizing, sqlx::migrate! on boot
    signing.rs               loads the services' Ed25519 keys by kid; the only place that signs
    account.rs               register, verify email, login, lockout, password reset, argon2id params
    session.rs               access token mint, refresh rotation and reuse detection, revoke
    license.rs               license key issuance, certificate signing, rotation, revocation
    ticket.rs                join ticket issuance; the license gate lives here
    listing.rs               server registration, heartbeat verification, delisting, sweeper task
    browser.rs               browse and detail queries, pagination, filters
    mail.rs                  outbox table + delivery worker calling the external email provider's HTTPS API behind a `Mailer` trait; a fake for tests
    rate_limit.rs            route limits, per-IP and per-account keying, trusted-proxy handling
    migrations/
      0001_account.sql       account.* schema
      0002_session.sql       session.* schema
      0003_license.sql       license.* schema
      0004_listing.sql       listing.* schema
  tests/
    account_flow.rs          register, verify, login, reset through the router
    session_flow.rs          rotation, reuse detection, revocation, expiry
    license_flow.rs          issuance, certificate, rotation, revocation
    ticket_flow.rs           minting gated by license state
    listing_flow.rs          register, heartbeat, delist, sweep, spoof rejection
    browser_flow.rs          filters, pagination, staleness
    loadtest.rs              heartbeat and browse load, ignored by default

apps/services/
  Cargo.toml                 workspace deps only (rule 7)
  src/
    main.rs                  args, config, tracing, AppState and the router from sixm_central, serve; no logic
```

```text
crates/core/security/                       # sixm-security, core, #![forbid(unsafe_code)]
  src/
    lib.rs                                  # crate doc + mods + pub use
    error.rs                                # Error + Result
    key.rs                                  # KeyId, PublicKeySet, the embedded release keys
    signature.rs                            # Ed25519 sign/verify over the fixed layouts
    token.rs                                # SessionToken: 115 B
    ticket.rs                               # JoinTicket: 163 B, nonce, server key binding
    license.rs                              # LicenseCertificate: 135 B, max_players, validity; LicenseFile (TOML), ServerIdentity keypair, dev fallback
    admission.rs                            # AdmissionMode, PlayerCount, admit() -> admit or refuse
    services/
      services.rs                           # ServicesClient: base URL, rustls, retry policy, error mapping
      api.rs                                # request and response structs, bitcode, serde where needed
    rate.rs                                 # Bucket and RateLimiter, injected clock
```

`sixm-server` gains three modules; it stays an app that wires crates (rule 6):

```text
apps/server/src/
  main.rs        # existing: args, config, wiring
  config.rs      # [license], [services], [admission] sections of server.cfg
  license.rs     # `--issue-license` subcommand; loads sixm-license.toml via sixm_security::license
  admission.rs   # builds sixm_security::admission::Admission, calls it on every join
  listing.rs     # spawns the registration and heartbeat task in the tokio runtime
```

Rationale for the split: everything a server or a test must reason about without a game, a database or a
socket sits in `sixm-security` (tokens, admission, license file, rate limits); the HTTP surface sits in
`sixm-central`, which `apps/services` only serves; the server app only wires.

### 2. Public interfaces

```rust
// sixm-security::key
pub struct KeyId(u16);
pub struct PublicKeySet { /* kid -> ed25519_dalek::VerifyingKey */ }

impl PublicKeySet {
    pub fn embedded() -> &'static Self;
    pub fn insert(&mut self, id: KeyId, key: [u8; 32]);
    pub fn verify(&self, kid: KeyId, signed: &[u8], signature: &[u8; 64]) -> Result<(), Error>;
}

// sixm-security::token, with ticket.rs's JoinTicket and license.rs's LicenseCertificate:
// one signed-artifact shape, three types
pub trait SignedPayload: Sized {
    const ENCODED_LEN: usize;
    fn kid(&self) -> KeyId;
    fn expires_at(&self) -> Timestamp;
    fn encode(&self) -> [u8; 115];                  // per-type length; see the three impls
    fn decode(bytes: &[u8]) -> Result<Self, Error>;
    fn signed_bytes(&self) -> &[u8];
}

pub struct SessionToken { pub account_id: AccountId, pub session_id: SessionId,
                          pub issued_at: Timestamp, pub expires_at: Timestamp, pub kid: KeyId }
pub struct JoinTicket { pub nonce: TicketNonce, pub account_id: AccountId, pub session_id: SessionId,
                        pub server_key: [u8; 32], pub issued_at: Timestamp,
                        pub expires_at: Timestamp, pub kid: KeyId }
pub struct LicenseCertificate { pub license_id: LicenseId, pub server_key: [u8; 32],
                                pub issued_at: Timestamp, pub expires_at: Timestamp,
                                pub max_players: u32, pub kid: KeyId }   // 0 = uncapped

impl SessionToken      { pub fn verify(&self, keys: &PublicKeySet, now: Timestamp) -> Result<(), Error>; }
impl JoinTicket        { pub fn verify(&self, keys: &PublicKeySet, now: Timestamp,
                                       server_key: [u8; 32]) -> Result<(), Error>; }
impl LicenseCertificate{ pub fn verify(&self, keys: &PublicKeySet, now: Timestamp) -> Result<(), Error>; }

// sixm-security::admission
pub enum AdmissionMode { Licensed { certificate: LicenseCertificate }, Developer { reason: DeveloperReason } }

pub struct AdmissionRequest<'a> { pub ticket: Option<&'a JoinTicket>, pub local_id: Option<LocalId>,
                                  pub players_online: u32, pub now: Timestamp }

pub struct Admitted { pub player: PlayerIdentity, pub nonce: TicketNonce }

pub struct Admission { /* mode, cap, nonce cache, clock */ }

impl Admission {
    pub fn new(mode: AdmissionMode, identity: Option<ServerIdentity>, clock: Arc<dyn Clock>) -> Self;
    pub fn cap(&self) -> Option<u32>;                       // Some(8) in developer mode
    pub fn admit(&mut self, request: &AdmissionRequest<'_>) -> Result<Admitted, AdmissionError>;
}

pub enum AdmissionError { OverCap { cap: u32 }, MissingTicket, BadTicket(Error), TicketReused,
                          ServerKeyMismatch, DeveloperOnly, LocalIdRequired }

// sixm-security::license
pub struct ServerIdentity { /* ed25519 signing key, never serialised out of LicenseFile */ }
pub struct LicenseFile { pub certificate: LicenseCertificate, pub identity: ServerIdentity }

impl LicenseFile {
    pub fn load(path: &Path) -> Result<Self, Error>;
    pub fn save(&self, path: &Path) -> Result<(), Error>;   // 0600 / owner-only ACL
    pub fn generate_identity() -> ServerIdentity;
    pub fn sign(&self, bytes: &[u8]) -> [u8; 64];
}

// sixm-security::services
pub struct ServicesClient { /* reqwest::Client, base url, PublicKeySet, timeout, backoff */ }
pub struct Session { pub access: SessionToken, pub refresh: RefreshSecret, pub expires_at: Timestamp }

impl ServicesClient {
    pub fn new(config: ServicesConfig) -> Result<Self, Error>;
    pub async fn register(&self, email: &str, password: &str, display_name: &str) -> Result<(), Error>;
    pub async fn verify_email(&self, secret: &EmailSecret) -> Result<(), Error>;
    pub async fn login(&self, email: &str, password: &str) -> Result<Session, Error>;
    pub async fn refresh(&self, session: &mut Session) -> Result<(), Error>;
    pub async fn revoke(&self, session: &Session) -> Result<(), Error>;
    pub async fn request_join_ticket(&self, session: &Session, server: [u8; 32])
        -> Result<JoinTicket, Error>;
    pub async fn browse(&self, query: &BrowseQuery) -> Result<ServerPage, Error>;
    pub async fn register_server(&self, license: &LicenseFile, info: &ServerInfo)
        -> Result<ServerHandle, Error>;
    pub async fn heartbeat(&self, handle: &ServerHandle, license: &LicenseFile, stats: &ServerStats)
        -> Result<HeartbeatAck, Error>;
    pub async fn delist(&self, handle: &ServerHandle, license: &LicenseFile) -> Result<(), Error>;
}

// crates/core/central/src/app.rs — the public surface of sixm-central
pub struct AppState { /* pool, keys, clock, limiters, mailer */ }
pub fn build_router(state: AppState) -> axum::Router;
```

### 3. Data

Tables, one schema per context. `citext` needs `CREATE EXTENSION IF NOT EXISTS citext` in migration 1;
`uuid` ids are generated by the database; hashes are SHA-256 (32 bytes) unless stated.

```sql
-- account.*
CREATE TABLE account.account (
  id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  email             citext NOT NULL UNIQUE,
  email_verified_at timestamptz NULL,
  password_hash     text NOT NULL,               -- PHC string, ~97 bytes, self-describing parameters
  display_name      varchar(32) NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  disabled_at       timestamptz NULL,
  failed_attempts   smallint NOT NULL DEFAULT 0,
  locked_until      timestamptz NULL
);

CREATE TABLE account.email_verification (
  id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id  uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  secret_hash bytea NOT NULL UNIQUE,             -- 32 B
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL,              -- created_at + 24 h
  consumed_at timestamptz NULL
);

CREATE TABLE account.password_reset (            -- same shape, 30 min expiry
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  secret_hash bytea NOT NULL UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL,
  consumed_at timestamptz NULL
);

CREATE TABLE account.mail_job (                  -- outbox so a provider outage cannot lose a verify mail
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  to_address citext NOT NULL,
  template   text NOT NULL,                      -- 'verify_email' | 'password_reset'
  payload    jsonb NOT NULL,
  attempts   smallint NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(),
  sent_at    timestamptz NULL
);

-- session.*
CREATE TABLE session.session (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id   uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  refresh_hash bytea NOT NULL UNIQUE,            -- 32 B, SHA-256 of the 32-byte refresh token
  parent_id    uuid NULL REFERENCES session.session(id),  -- rotation chain, for reuse detection
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_used_at timestamptz NOT NULL DEFAULT now(),
  expires_at   timestamptz NOT NULL,             -- created_at + 30 days
  revoked_at   timestamptz NULL,
  client_ip    inet NULL,                        -- truncated to /24 or /64
  user_agent   varchar(128) NULL
);

-- license.*
CREATE TABLE license.license (
  id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  key_hash       bytea NOT NULL UNIQUE,          -- 32 B, SHA-256 of the 32-byte license key
  server_key     bytea NOT NULL UNIQUE,          -- 32 B, Ed25519 public key
  previous_key   bytea NULL,                     -- 32 B, kept only during a rotation window
  previous_until timestamptz NULL,
  operator_email citext NOT NULL,
  status         smallint NOT NULL DEFAULT 0,    -- 0 active, 1 revoked
  max_players    integer NOT NULL DEFAULT 0,     -- 0 = uncapped
  issued_at      timestamptz NOT NULL DEFAULT now(),
  expires_at     timestamptz NOT NULL,           -- issued_at + 1 year
  revoked_at     timestamptz NULL,
  revoke_reason  text NULL
);

-- listing.*
CREATE TABLE listing.server (
  id               uuid PRIMARY KEY,             -- = license id, one listing per license
  license_id       uuid NOT NULL UNIQUE REFERENCES license.license(id),
  public_key       bytea NOT NULL,               -- 32 B, must equal license.server_key
  name             varchar(64) NOT NULL,
  address          varchar(64) NOT NULL,         -- signed; host:port, IPv6 in brackets
  region           varchar(16) NOT NULL,
  tags             text[] NOT NULL DEFAULT '{}',
  players_online   smallint NOT NULL DEFAULT 0,
  max_players      smallint NOT NULL DEFAULT 0,
  tick_rate        smallint NOT NULL DEFAULT 30,
  protocol_version smallint NOT NULL,
  info             jsonb NOT NULL DEFAULT '{}',  -- capped at 1 KiB by the handler
  info_digest      bytea NOT NULL,               -- 16 B
  last_sequence    bigint NOT NULL DEFAULT 0,    -- monotonic guard against replay
  listed           boolean NOT NULL DEFAULT true,
  first_seen_at    timestamptz NOT NULL DEFAULT now(),
  last_heartbeat_at timestamptz NOT NULL DEFAULT now(),
  observed_ip      inet NULL                     -- truncated; mismatch is a metric, not an error
);
CREATE INDEX server_listed_heartbeat ON listing.server (last_heartbeat_at DESC) WHERE listed;
```

Token layouts, both directions, offsets in bytes:

```text
SessionToken (115 B)                 JoinTicket (163 B)                LicenseCertificate (135 B)
  0  version        u8                 0  version        u8              0  version     u8
  1  kid            u16 LE             1  kid            u16 LE          1  kid         u16 LE
  3  issued_at      u64 LE             3  issued_at      u64 LE          3  license_id  16 B
 11  expires_at     u64 LE            11  expires_at     u64 LE         19  server_key  32 B
 19  account_id     16 B              19  nonce          16 B           51  issued_at   u64 LE
 35  session_id     16 B              35  account_id     16 B           59  expires_at  u64 LE
 51  signature      64 B              51  session_id     16 B           67  max_players u32 LE
                                      67  server_key     32 B           71  signature   64 B
                                      99  signature      64 B
```

Heartbeat message: §6.2 (39 B fixed + strings, ≈ 320 B typical, 512 B cap). `HeartbeatAck`:
`listed u8, license_state u8, next_interval_s u16, signing_keys u8 + n × (u16 + 32)`.

API endpoints, `/v1`, `bitcode` bodies unless marked JSON, all over HTTPS with `Cache-Control: no-store` on
anything carrying a credential:

| Method | Path | Credential | Purpose |
|---|---|---|---|
| POST | `/accounts` | none | register; sends the verification mail |
| POST | `/accounts/verify` | 32-byte secret | mark the email verified |
| POST | `/accounts/password-resets` | none | send a reset mail |
| POST | `/accounts/password-resets/{secret}` | 32-byte secret | set the new password, revoke all sessions |
| POST | `/sessions` | email + password | log in, return access + refresh |
| POST | `/sessions/refresh` | refresh token | rotate, return a new access token |
| POST | `/sessions/revoke` | access token | revoke this session |
| DELETE | `/account` | access token | soft-delete, then hard delete after 30 days |
| POST | `/licenses` | admin token | issue a license key (v1: manual) |
| POST | `/licenses/certificates` | license key | sign a certificate for a public key; rotate |
| POST | `/licenses/{id}/revoke` | admin token | revoke with a reason |
| POST | `/join-tickets` | access token | mint a 60 s ticket for one server key |
| POST | `/servers` | license certificate + identity signature | register or update a listing |
| POST | `/servers/{id}/heartbeat` | identity signature | heartbeat (§6.2) |
| POST | `/servers/{id}/delist` | identity signature | leave the list until re-registration |
| GET | `/servers` | optional access token | browse: page, filters, sort |
| GET | `/servers/{id}` | optional access token | detail, 304-style when `digest` matches |
| GET | `/signing-keys` | none | current `kid` → public key, for rotation recovery |
| GET | `/healthz` | none | liveness and migration state, no version detail |

`sixm-server` config additions:

```toml
[license]
path = "sixm-license.toml"        # missing file means developer mode; the log says why

[services]
enabled = true                    # false = offline/LAN mode, no registration and no heartbeat
base_url = "https://services.sixm.example"
request_timeout_ms = 5000         # initial; heartbeat retries with backoff up to 3 x interval

[admission]
mode = "auto"                     # auto | licensed | developer
join_secret = ""                  # non-empty: developer-mode joins require it
```

### 4. Flows

**F1 — Register, verify, log in.**

1. Launcher `POST /accounts` with email, password, display name. Services validate the format, check the
   per-IP limit, check the email is unused, hash with argon2id under the semaphore, insert the account
   unverified and a `mail_job`, and return `202` with no distinction between "created" and "already exists"
   beyond the email the user typed.
2. The mail worker sends the link with the 32-byte secret; the job is retried 5 times with backoff
   (delivery channel: open question 2).
3. `POST /accounts/verify` sets `email_verified_at`. The secret is consumed.
4. `POST /sessions` with email and password: verify the hash, reset `failed_attempts`, mint a 15-minute access
   token and a 30-day refresh token, store only the refresh hash, return both plus `expires_at`.
5. The launcher keeps the refresh token in the OS credential store and the access token in memory.

Failure cases: weak password or bad email → `422` with a field list; duplicate email → same `202` as success
plus a "this address is already registered" mail to the existing account (no enumeration oracle); unverified
login → `403 EmailNotVerified` and a fresh verification mail at most once per hour; wrong password → `401`
after the same dummy-hash delay, `failed_attempts += 1`; ten consecutive failures → locked 15 min, doubling
to 24 h; mail delivery down → the account still exists and verification is retryable, the job stays queued;
argon2 semaphore saturated → `503` with `Retry-After: 1`.

**F2 — A player joins a licensed server.**

```mermaid
sequenceDiagram
    participant L as Launcher
    participant S as sixm-services
    participant C as Client DLL in the game process
    participant G as Licensed server
    L->>S: POST /sessions
    S-->>L: access 15 min, refresh 30 d
    L->>S: GET /servers?region=eu
    S-->>L: listings incl. server public key
    L->>S: POST /join-tickets for that key
    S->>S: license active and bound to that key
    S-->>L: join ticket 163 B, 60 s, single use
    L->>C: launch file: address and ticket
    C->>G: QUIC connect plus ticket
    G->>G: verify signature offline against embedded keys
    G-->>C: admitted as account id
```

1. Browse (§7), pick a server, read its public key from the listing.
2. The launcher requests a ticket. Services check the access token, the license is `active` and `server_key`
   equals the requested key, and `max_players` is not exceeded by the last heartbeat; mint the ticket with a
   fresh nonce. This is the only services call on the join path, and the game process makes none
   ([security.md](security.md) §7.2).
3. The launcher writes the address and the ticket to the launch file; the game process connects and the
   handshake carries the ticket (`networking.md` owns the message).
4. The server verifies: signature and `kid` in the embedded set, `expires_at > now` with 60 s skew allowance,
   `server_key == own identity key`, nonce unseen, `players_online < cap`. It records the nonce for 60 s,
   admits the player as `account_id`, and the game session begins with no further services traffic.

Failure cases: no ticket but licensed mode → `MissingTicket`, the launcher requests one and rewrites the
launch file once; expired ticket → `BadTicket(Expired)`, the game process reports `ticket_expired` and retries
once with a new ticket from the launcher, then a message; wrong server key (a ticket for another
server) → `ServerKeyMismatch` and an audit log line; nonce seen → `TicketReused`, rejected and logged as
possible theft; services unreachable at step 2 → the launcher offers the other servers and states why;
services unreachable at step 4 → irrelevant, the check is offline; over cap → `OverCap` with the number.

**F3 — A player joins a developer-mode server with no services.**

1. The launcher sees the server is not in the list (direct connect by address), reads no access token.
2. The client connects with a local identity: a 16-byte id from its config dir, or a fresh one, plus the
   `join_secret` if the operator set it.
3. The server is in `Developer` mode: `admit` checks the cap and the secret and returns the local id.
4. Nothing leaves the machine except the QUIC session itself.

Failure cases: ninth player → `OverCap { cap: 8 }`, shown verbatim; wrong or missing secret →
`LocalIdRequired`/refused with one retry; the player expected central identity → the launcher says the server
is in developer mode and their central account will not be used there; the operator later installs a license →
restart in licensed mode, and local ids do not carry over (documented, no migration).

**F4 — Expired access token.**

1. The launcher sees `expires_at` within 5 minutes and calls `POST /sessions/refresh`.
2. Services validate the refresh hash with `FOR UPDATE`, mark the row used, insert a child session row and
   return a new pair. Reuse of the old token afterwards revokes the whole chain.

Failure cases: refresh expired (30 days) → `401`, back to F1; refresh reused → `401` plus revocation of every
session in the chain and a mail to the account; services down during a game session → nothing happens, the
game continues (property 1), and the next API call refreshes or asks for a re-login; clock skew in the
launcher → the launcher always trusts `expires_at` from the response, never its own clock.

**F5 — Revoked license.**

1. The next heartbeat (≤ 30 s) returns `LicenseState::Revoked`.
2. The server delists itself, logs the reason, switches admission to `Developer`, keeps playing users.
3. Services refuse new tickets for that key at once, so new joins fail at F2 step 2 even before the server
   hears the news.

Failure cases: the server is offline when revocation happens → it discovers it on the first heartbeat after
returning, and until then its tickets were already refused by the services; the server is a fork that ignores
the ack → it stays delisted and its players cannot obtain tickets; more than 8 connected → they stay, new
joins are refused until the count drops (§5).

**F6 — Heartbeat loss.**

1. A heartbeat times out or fails: retry after 5 s, then 15 s, then every interval; each failure is logged
   once per state change, not per attempt.
2. After 90 s without a successful heartbeat the sweeper marks the row unlisted and the browser stops showing
   it. Players are unaffected.
3. On recovery the next heartbeat re-lists the server (one interval at most) and resets the retry state.

Failure cases: the services are down for hours → the server keeps running, unlisted; the game is unaffected;
on return, `sequence` continues and `last_sequence` is behind, so the heartbeat is accepted; a network that
blackholes rather than refuses → the 5 s timeout is what detects it, so the interval arithmetic holds; the
server's clock jumps backwards → `sent_unix` is only informational, and `sequence` is the guard.

### 5. Work order

Sizes: S ≤ 1 day, M 1–3 days.

| # | Step | Milestone | Size | Depends on |
|---|---|---|---|---|
| 1 | `sixm-security::key` and `signature.rs`: key set by `kid`, sign and verify, error type | M3 | S | — |
| 2 | `token.rs`, `ticket.rs` and `license.rs`: `SessionToken`, `JoinTicket`, `LicenseCertificate` encode/decode with fixed offsets | M3 | S | 1 |
| 3 | `sixm-security::admission`: modes, cap 8, ticket check, nonce cache, local ids | M3 | M | 2 |
| 4 | `sixm-server` developer-mode path: config, `admission` wiring, refusal message, log line | M3 | S | 3 |
| 5 | `sixm-security::license`: license file TOML, identity keypair generation, dev fallback reasons | M8 | S | 2 |
| 6 | `sixm-central` skeleton: config, `db.rs`, migrations, `app.rs`, `healthz`, tracing; `apps/services` stays a `main.rs` | M8 | S | — |
| 7 | `account.rs` register + argon2id parameters + lockout fields | M8 | M | 6 |
| 8 | `mail.rs` outbox and worker, fake mailer for tests, verification endpoint | M8 | M | 7 |
| 9 | `session.rs` login, access token mint, refresh rotation and reuse detection, revoke | M8 | M | 7 |
| 10 | Password reset flow, end to end | M8 | S | 9 |
| 11 | `license.rs` issuance, certificate signing, rotation, revocation; admin token guard | M8 | M | 6, 5 |
| 12 | `ticket.rs` join ticket issuance with the license gate | M8 | S | 9, 11 |
| 13 | `listing.rs` registration, heartbeat verification, `sequence` guard, delisting, sweeper | M8 | M | 11 |
| 14 | `browser.rs` browse and detail, filters, pagination, staleness window | M8 | S | 13 |
| 15 | `rate_limit.rs` on every route plus the argon2 semaphore and trusted-proxy handling | M8 | S | 9, 13 |
| 16 | `sixm-security::services` client and `sixm-server` licensed mode: register, heartbeat task, admission via tickets, dev fallback | M8 | M | 4, 12, 13 |
| 17 | Retention jobs: IP truncation and nulling, soft-delete purge, expired secret cleanup | M8 | S | 9, 11 |
| 18 | Signing-key rotation: publish, embed, `GET /signing-keys`, runbook in this document | M8 | S | 6 |
| 19 | Launcher account, browser and connect UI against these endpoints | M8 | M | 9, 14, 16 |

Steps 1–4 are the M3 "dev auth mode" path: no services, no license, cap 8, and the token and admission
primitives that M4 reuses for reconnect identity.

### 6. Tests

| # | Unit | Integration | Load / manual |
|---|---|---|---|
| 1 | sign/verify round trip, tampered byte, wrong `kid`, unknown `kid` | — | — |
| 2 | encode/decode all three types, truncated and over-long input rejected, bit-exact fixture checked in | — | — |
| 3 | cap boundary at 8 and 9, expired ticket, wrong server key, nonce reuse, clock skew 59/61 s | ticket from a fake signer end to end | — |
| 4 | — | two servers, one licensed one not, join and refusal paths | manual: 9th client refused |
| 5 | file round trip, permissions on each platform, expired and foreign-key certificates refused | — | — |
| 6 | config defaults and parsing | boots against a throwaway database, migrations are idempotent | — |
| 7 | argon2 parameters are the ones configured, PHC round trip, rehash-on-login when parameters changed | register and login through the router | 100 concurrent logins on 4 cores, p99 latency and peak RSS recorded |
| 8 | outbox retry and failure counters | fake mailer asserts one link per request, no duplicate mails | — |
| 9 | refresh chain, reuse detection revokes the chain, expiry boundaries | login, refresh, reuse, revoke via the router | — |
| 10 | reset secret single use and expiry | full reset then old password rejected, sessions revoked | — |
| 11 | certificate signature and `max_players` field, revocation state machine | issue, certificate, heartbeat acks revoked, rotation | — |
| 12 | gate refuses unknown, revoked and expired licenses | ticket minted only for the licensed key | — |
| 13 | signature over `sha256(body)`, `sequence` regression refused, stale heartbeat | register, 3 heartbeats, delist, sweep | **heartbeat load test**: 2 000 virtual servers at 30 s for 30 min, p99 handler < 50 ms, 0 lost heartbeats, CPU and DB writes/s recorded (see below) |
| 14 | filter and page arithmetic | 2 000 seeded listings, page size, staleness exclusion | 500 simulated browsers at 2/min, p99 < 100 ms |
| 15 | bucket refill with an injected clock, key extraction, `X-Forwarded-For` ignored without a trusted proxy | every route returns 429 at the documented limit | 1 000 rps of `/sessions` from one IP stays bounded |
| 16 | — | licensed server against a real services instance on localhost: register, heartbeat, admit a player, revoke, fall back to developer mode | services killed mid-session: players stay, server unlists, recovers |
| 17 | retention boundaries with an injected clock | rows nulled and purged as documented | — |
| 18 | two keys in the set, old still verifying until retired | `GET /signing-keys` matches the embedded set | — |
| 19 | — | launcher connect against a local services instance | manual: cold start to in-game |

The heartbeat load test is the one benchmark this document owns (D15 is silent on the services, so the budget
is defined here): 2 000 servers, 30 s interval, 30 minutes is 120 000 heartbeats, 66.7/s. Pass criteria: p99
handler latency < 50 ms, no 5xx, memory flat, database CPU < 25 %, and the sweeper marks nothing stale.
Second run at 20 000 servers (667/s) records the ceiling for the M9 capacity note. `sixm-bot` gets a
`--fake-servers N` mode for this, so the load test needs no real game servers (observability.md owns the bot
runner).

### 7. Spike dependencies

- **M1 spike 6 (outbound networking from the DLL under larp, R3).** No services call is made from the game
  process: the launcher requests the join ticket ([security.md](security.md) §7.2), so spike 6 only has to
  cover the QUIC session between the client DLL and the game server. **If that fails:** the launcher opens a
  loopback IPC channel and relays the session, the same relay [launcher.md](launcher.md) describes for its
  connect target; it is no longer on the ticket path. That is an ADR plus one step in M8 (open question 9).
- **M8 hosting decision (open question 1).** TLS termination in-process with `rustls` versus a reverse proxy
  in front. Nothing in the code depends on the answer except `rate_limit.rs`'s trusted-proxy setting, which is
  why step 15 is the last of the account/license group.
- **Nothing else in this document waits on a spike.** The services run on a machine with no game and no
  runtime layer, so M8 can proceed in parallel with the M1–M7 critical path.

## Open questions

1. Hosting and TLS: resolved. TLS terminates in-process with `rustls` and ACME certificates; no reverse proxy, so
   `X-Forwarded-For` is never trusted. One binary, fewer moving parts for a two-person team.
2. Email delivery: resolved. An external transactional email provider through its HTTPS API; SixM runs no
   mail server. The provider sits behind the `Mailer` trait, so a fork can plug in its own. Which provider is
   picked in M8 step 8 (needs a sending domain with SPF/DKIM).
3. **Where the services code lives.** Resolved by [ADR-0024](decisions/0024-central-services-crate.md).
4. Who may obtain a license: resolved. v1 keys are issued manually by the maintainers over the admin API;
   self-service is Later and needs its own abuse design.
5. Revoked license with more than 8 players: resolved. Connected players stay, new joins are refused, nobody is
   kicked. Enforcement lives in the services (D9); punishing players for an operator's revocation buys nothing.
6. **Rate limiting and heartbeat capacity beyond one instance (M9).** Counters are in-process and the
   heartbeat figures assume one PostgreSQL. The shared-store design and the sharding threshold are M9 work.
7. **Verified names and listing trust (Later).** Nothing marks a listing as "official" beyond the license
   gate. Is a verified-name tier wanted, and on what evidence?
8. **Ban portability across servers (M8).** A ticket carries `account_id` only. Whether the services should
   host a shared ban list, and whether operators may see any account data, is undesigned and interacts with
   §10.
9. **Client-side outbound networking under larp (M1 spike 6).** Resolved for the services: the launcher
   requests the join ticket ([security.md](security.md) §7.2), so no HTTPS call leaves the game process and
   the ticket relay described in part 7 is not needed. What stays open is the QUIC session itself; if spike 6
   fails there, the launcher relay is the fallback (an ADR plus one step in M8).
10. **Developer-mode local ids (M3).** Proposed: client-generated, stored in the client config dir, unsigned,
    optionally protected by a shared `join_secret`. Signing them with the server's identity key would make
    them unforgeable but still local. Needs the owner's call before step 3.
11. **Signing-key rotation overlap (M8).** Proposed: keep the retired key published for one day after the last
    artifact it signed expires. Long-lived license certificates do not block retirement because the services
    re-sign on rotation, but a server offline for longer than the overlap needs `GET /signing-keys`. Confirm
    the overlap.
12. **Handshake field name.** Resolved: `Hello` carries the join ticket ([networking.md](networking.md)).
