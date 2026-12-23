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
2. **Licensing is enforced where the secrets are**, in the services, not in the public binary. The binary-level
   cap is a speed bump; the enforceable part is "who gets a signed admission and who appears on the list".

## 1. Scope and boundaries

In scope:

- Accounts: register, email verification, login, password reset, sessions.
- License keys: issuance, binding to a server identity key, revocation, the license file.
- Admission to a server: short-lived join tickets for licensed servers, local identities in developer mode.
- Master list: server registration, heartbeat, delisting, anti-spoofing.
- Server browser API for the launcher ([launcher.md](launcher.md)) and later the in-game browser (M7).
- Rate limits, abuse controls, secrets handling, retention.
- Per-server ban lists (§4.1, [ADR-0034](decisions/0034-per-server-bans.md)): the operator's own list,
  checked by the server at admission. The services host no shared or global ban list in v1.
- Diagnostics report upload (§8.1) and listing moderation (§6.4): explicit user actions, both rate-limited.
- Service operations (§13): monitoring, alerting, backup and restore, incident and key-compromise response.

Out of scope:

- Anti-cheat (not in v1, [D7](../bootstrap/00-context.md)).
- Payments, invoicing, a web console for operators. v1 issuance is an operator action through the API with
  a privileged token; a UI comes later.
- Discord and Steam identity ([D14](../bootstrap/00-context.md) Later).
- Any call to the publisher's online services, and any game asset ([R5](../bootstrap/00-context.md)).
  The services store SixM data only: accounts, licenses, listings.

## 2. Service topology

One binary, `sixm-services` (`apps/services/`, a thin `main.rs` over `sixm-central` in
`crates/core/central/`), run as one deployment next to one PostgreSQL database. **V1 is a single
services instance** ([ADR-0035](decisions/0035-single-instance-services-v1.md)): rate-limit counters are
in-process, and §6.2 gives the capacity that decision holds to (2,000 listed servers initial target,
measured to 20,000 heartbeats at 667/s in M8-010). Multi-instance operation (shared rate-limit store,
sharding) is Later, triggered by the measurements in M9-012, not built speculatively in M8.
Inside, five bounded contexts
with their own module tree, their own tables and their own router, mounted by one `axum::Router`:

| Context | Owns | Tables |
|---|---|---|
| `account` | accounts, credentials, verification, password reset | `account.*` |
| `session` | access and refresh tokens, revocation | `session.*` |
| `license` | license keys, certificates, revocation | `license.*` |
| `listing` | master list registration, heartbeat, delisting, browse queries | `listing.*` |
| `report` | diagnostics reports of players (§8.1) | `report.*`, and a folder |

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

Other proposed dependencies, each behind one module: `reqwest` (rustls; the `services.rs` client), `ureq` (rustls; the email
provider's HTTPS API in `mail.rs`, as the launcher uses it for updates),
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
and sustains at most 8 / 0.05 s = 160 verifications/s in theory. That ceiling is deliberately above any
plausible login rate at the §6.2 target size (2,000 servers; players, not servers, log in, and a login is
one verification per player session, not per heartbeat — heartbeats need no argon2 at all). If measurement
in M8 step 7 shows real login peaks near the ceiling, the answer is more cores or a second instance
(ADR-0035), not weaker parameters. The PHC string is self-describing, so raising the parameters later re-hashes on the next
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

The services sign with Ed25519 keys identified by a `u16` key id, in **two purpose-separated sets** —
this split is what makes rotation arithmetic possible:

| Set | Signs | Longest artifact | Retire a `kid` only after |
|---|---|---|---|
| Auth (`kid` allocation from 1) | session tokens (15 min), join tickets (60 s) | 15 min | last issuance + 15 min + 1 day grace (initial, tune in M8-015) |
| License (`kid` allocation from 32768) | license certificates (1 year) | 1 year | every certificate it signed has expired or been re-signed, + 1 day grace |

One shared set was the earlier text and it cannot work: a 1-day overlap retires the key that signed
1-year certificates, and every offline server holding one stops verifying its own license. With the
split, an auth rotation completes in about a day; a license rotation completes only when the last old
certificate expires or every operator has re-fetched (operators fetch on rotation, §5, so in practice
the re-sign path is the fast one). Each SixM release embeds the current public keys of both sets in
`sixm-security::key`, so verification works offline. `GET /v1/signing-keys` returns both sets so a
server or launcher that has been offline across a rotation can refresh without a release. Key
compromise is not rotation: see the runbook in §13.

**Rotation runbook.** Rotation is a deploy action plus a release; there is no code path that retires a
key on its own in v1.

1. Generate a new Ed25519 keypair offline and assign it the next free `kid` in the set being rotated:
   auth `1..=32767`, license `32768..=65535` (`AUTH_KID_MIN`, `LICENSE_KID_MIN`). Never reuse a retired
   `kid`.
2. Publish its public key under the new `kid` in the next release by adding it to
   `sixm-security::key::PublicKeySet::embedded()` and its checked-in fixture
   (`crates/core/security/tests/fixtures/embedded_keys.toml`: `purpose`, `kid` and `public_key`;
   never commit a production private seed — `seed` is optional and test-only), and add its secret to
   the services config outside the repository. Signing picks the newest `kid` for the artifact's
   purpose (`SigningKeys::sign_for`: the largest loaded `kid` in that purpose's range), so auth and
   license rotations are independent and new artifacts use the new key while the old key remains
   loaded for verification.
3. Keep the old key loaded and embedded until its `retired_at` deadline: an auth `kid` at
   `auth_retired_at(last_issuance)` — last issuance + 15 min (900 s,
   `AUTH_ARTIFACT_LIFETIME_SECS`) + the 1-day grace; a license `kid` at
   `license_retired_at(last_certificate_expiry_or_resign)` — once every certificate it signed has
   expired or been re-signed, + the same 1-day grace. The 1-day overlap is **86,400 s**
   (the constant `RETIRED_KEY_OVERLAP_SECS = 86_400` the code reads).
4. At or after `retired_at`, retire it: remove the old public key from the embedded set and fixture,
   remove its secret from the services config, and ship the next release with the `kid` gone.
   Verification then fails closed with `UnknownKid` for artifacts signed by the retired `kid`.
5. A server or launcher offline across the whole overlap window cannot verify new artifacts after the
   old `kid` is removed: once it can reach the services it refreshes through `GET /v1/signing-keys`
   (the same `KeyList` encoding the heartbeat ack carries) and replaces its key set; the endpoint and
   `PublicKeySet::embedded()` carry the same `kid`s and keys (`signing_keys_matches_embedded`).

Clock skew on expiry checks is per artifact, `min(60 s, lifetime / 6)` (initial, tune in M8):
session token 60 s (900/6 = 150, capped), join ticket 10 s (60/6), certificate 60 s (its real
protection is the services' own expiry check at mint/registration time, §5–§6). A single flat 60 s
allowance on the 60-second ticket would triple its usable window (issued−60 s to expiry+60 s) and
quietly defeat the revocation-within-a-minute property of §4.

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
own clock (10 s of skew, §3.3), and keeps a nonce set of issued tickets for one ticket lifetime to
make each one single-use. Nothing about the player's session, password or email is on the wire.

The binding is the replay defence, and it is total: a ticket minted for server A is worthless to
server B (`server_key` mismatch, rejected before any state is allocated), and the services refuse to
mint for the all-zero server key, so no wildcard ticket exists to strip. The replay window that
remains is one process lifetime: the nonce cache is in memory (§3.3, [security.md](security.md) §7.2),
so a ticket captured before a server restart can be replayed once after it within its 60 s life. That
residual is accepted and stated in [security.md](security.md) §13; persisting nonces would put a
database write on every join to close a 60-second window.

A licensed server that has been delisted or revoked keeps verifying tickets it already accepted; it stops
being able to *get* new ones within the ticket lifetime of the last mint.

The credential travels in the `Hello` field `ticket_len` + `ticket` of [networking.md](networking.md): the join
ticket (163 B) in licensed mode, absent in developer mode, where `dev_name` names the player.

### 4.1 Per-server ban list

Bans are **per server, owned by the operator, stored on the server** ([ADR-0034](decisions/0034-per-server-bans.md);
built by M8-020). This closes the gap in `Rejection::Banned` (`0x14`, [networking.md](networking.md)):
the code existed with nothing producing it. There is no shared or global ban list in v1.

- **Store.** `bans.toml` beside `server.cfg`, loaded at boot, owner-only (§5 file rules). One entry:
  subject, reason (≤ 256 B), banned-by (`console` or the resource name), `banned_at`, `expires_at`
  (0 = permanent). Cap **10,000 entries** (initial): at ~100 B an entry that is ~1 MB, and a server
  past that has a moderation operation, not a bigger file. Writes are atomic (temp file + rename)
  under one lock; a corrupt file fails the boot with the parse error named, never silently empties the
  list — a ban list that vanishes on a typo is worse than a server that refuses to start.
- **Subject.** Licensed mode: the 16-byte `AccountId` from the verified ticket — stable, unforgeable,
  and the only identity the services vouch for. Developer/offline mode: the persisted 16-byte local
  id (§11), recorded with the display name at ban time for the operator's benefit. A name-only ban is
  not offered: names are client-chosen and changeable, so a name ban is a suggestion an attacker
  ignores by retyping. (A player who regenerates a local id evades a developer-mode ban; that mode is
  the operator's own machine and data, §11 — stated, not hidden.)
- **Enforcement.** `sixm_security::admission` checks the list after identity is established (ticket
  verified, or local id presented) and before the capacity check, returning `Rejection::Banned`
  (`0x14`) with the stored reason and expiry when unexpired. Expired entries are dropped lazily on
  check and removed on save. In licensed mode the services will still mint a ticket for a banned
  account — the services do not know the list, by design — so the refusal lands at connect, visible
  to the player as "banned from this server", never as a services error. Bans never disconnect an
  already-admitted player; that is a kick, optionally followed by a ban (§5 revocation semantics
  apply to players too: nobody is silently dropped mid-session by a list edit).
- **Who can ban.** The server console (`ban`, `unban`, `banlist` commands), and server scripts through
  `players.ban` / `players.unban` host functions gated by a new `players.ban` capability
  ([scripting.md](scripting.md) §5 owns the capability enum). `players.admin`
  (kick, routing) is not reused: a kick is transient, a ban is persistent state another party must be
  able to audit, so they are separate grants.
- **Privacy.** A ban entry never leaves the server. The services see only the resulting absence of a
  join. Operators see only the `AccountId` already in their own ticket log — never an email (§7).
- **Built so far (M8-020): accounts.** The `Hello` carries no local id yet (open question 10), so a
  server without a license bans nobody and says why. The console takes the number of a player as the
  log has it (`player joined session=3 ... account=...`), a name or an account id, also of one of the
  last 256 players who left:

  ```text
  ban <player number | name | account> [30m|12h|7d|4w|permanent] [reason]
  unban <player number | name | account>
  banlist
  ```

  Without a duration a ban has no end. A script's ban also kicks the player. The server writes the
  whole file at each change, so it is edited by hand only while the server is stopped.
- **Global bans: none in v1.** A shared list would let one operator (or a compromised services
  account) exclude a player everywhere, with no appeal path and cross-server tracking built in.
  What the services do instead, for abuse of the services themselves (fraudulent registrations,
  ticket minting attacks): disable the account (`account.disabled_at`), which stops login and ticket
  minting centrally. That is a ToS action against an account, not a ban on a player, and it is the
  operator's (the project's) decision, recorded as such. A shared list can be revisited only by a
  new ADR with an appeal process designed first.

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

The glossary in [README.md](README.md) now follows this (§5): the license key authorises requests about
its own license (fetch a certificate, rotate the bound key) and signs nothing; the certificate is what
lifts developer mode and lists the server; and heartbeats are signed by the server identity key, not by
either of them.

**Issuance.** An administrator creates a license over the operator API (v1: manual, by the project owner;
the gating policy is open question 4), receiving a license key. On the server machine,
`sixm-server --issue-license` generates the identity keypair, calls
`POST /v1/licenses/certificates` with the license key and the public key, and writes
`sixm-license.toml` (mode 0600 on Unix, owner-only ACL on Windows). Two public keys per license are allowed
at once during rotation, for a **7-day window** (initial, tune in M8-004): long enough for an operator
to restart and re-heartbeat, short enough that a lost identity key stops working within a week even if
nobody checks. The window is recorded per license (`previous_until`, §3 data).

The command reads the license key from its standard input: every program on the machine can read an
argument. A `sixm-license.toml` that is there keeps its identity key, and with it the fingerprint that
players pinned; only the certificate is new. One that cannot be read is left alone, because the key in it
may be the only copy.

**Revocation** sets `license.status = revoked` with a reason. Effects, in order of speed: (a) no new join
tickets are minted for that key — immediate, at the next ticket request; (b) the listing disappears from
the browser — immediate, because browse filters on active licenses (§7) and revocation also clears
`listed`; (c) the server itself learns of it at its next heartbeat (≤ 30 s later, if the server can
reach the services), delists itself and drops to developer mode for new joins; if it cannot reach the
services it keeps its last known state until it can (property 1). The often-quoted "revoked delists
within one heartbeat interval" is effect (c) only; effects (a) and (b) are immediate and are what a
player in the browser experiences. (d) Already-connected players stay. That last choice is deliberate (property 1) and is the
one place where "revoked" is not "disconnected"; the server refuses new joins instead, and §6.5 explains the
count-down to the cap. It needs the owner's confirmation (open question 5).

**Operator loss of the identity keypair** means generating a new one and requesting a new certificate with the
same license key; the old public key stops being accepted at the next heartbeat. No grace window: a rotation
is an operator action, taken on purpose.

**Admin token.** The privileged credential above is a 32-byte random secret read from the environment
(`SIXM_SERVICES_ADMIN_TOKEN`), never from the config file, never logged, compared in constant time.
Rotation is a restart with a new value (v1); the blast radius of a leaked token is license issuance and
revocation, which is why there is exactly one such token, held by the project owner, and why §13's
key-compromise runbook covers it. (M8-004 asked what shape this has; this paragraph is the answer.)

**`[admission] mode = "auto"`** is decided in this order: no license file is developer mode; a certificate
that verifies with the embedded keys is licensed mode; one that another key signed is checked once more
with `GET /v1/signing-keys`, if `[services]` allows it (§3.3 step 5); everything else, an expired one too,
is developer mode with the reason in the log. With `mode = "licensed"` the server does not start instead.
The identity key of the file is the certificate key of the server in every mode.

**Developer mode** is the absence of a valid certificate: no `sixm-license.toml`, an expired one, or one that
fails verification against the embedded key set. The server logs the reason it is in developer mode, never
"guesses" a license, and caps at 8 players. The cap is a single constant in `sixm_security::admission`, and
the server refuses the ninth join with a message the client shows verbatim.

D9 accepts that a fork can delete the constant. §12 states plainly what remains enforceable.

## 6. Master list and heartbeat

### 6.1 Registration

`POST /v1/servers` with the license certificate, the server's public key, name, address, region, tick rate,
protocol version and tags, signed by the identity key. The master list verifies the certificate and signature,
checks the license is active, and stores one row per license. Registration is idempotent: repeating it
updates the row and returns the same `server id` (= license id).

That public key **is** the server's QUIC certificate key (one keypair, §5, [security.md](security.md) §7.3):
the server presents a self-signed certificate made with the identity key, so the fingerprint the client
pins is SHA-256 of that key's SubjectPublicKeyInfo, derivable locally from the listing's public key —
no second 32-byte field, and the §7 size arithmetic stands. Name and tags are validated at registration:
length (§6.2 struct), no control characters, and the reserved-name list (`sixm`, `official`, and two
dozen obvious variants, initial — the short list is a speed bump against impersonation-by-name, and §6.4
is explicit that buying trust this way has limits). A name on the reserved list refuses registration
with a static error; renaming off it is an operator action.

As built (M8-023): the whole name is compared, and each tag, without case, spaces and signs, and with
`0 1 4 5` read as `o i a s`. "Paris RP on SixM" is allowed. `reserved_names` in the config adds more.
Look-alike letters of other alphabets are not caught. The answer is 422 `reserved_name`.

### 6.2 Heartbeat

`POST /v1/servers/{id}/heartbeat`, one per 30 s (initial, tune in M8/M9). Derivation: the browser may show a
player count up to one interval stale (30 s), delisting needs three intervals to avoid flapping on a single
lost packet (90 s), and the sweep runs every 15 s so an unlisted server disappears from the browser within
90 + 15 s = 105 s worst case.

Message, `bitcode`-encoded body, signed as `"sixm-heartbeat-v1" || sha256(body)` with the identity key, the
signature in the header `x-sixm-signature`. The row knows which key has to have signed it, so no key id travels.
A registration and a delist are signed the same way with their own domains:

```rust
pub struct Heartbeat {
    pub server_id: ServerId,      // 16 B
    pub sequence: u64,            // 8 B, only goes up; a server starts at its Unix time in ms
    pub players_online: u16,      // 2 B
    pub max_players: u16,         // 2 B
    pub tick_rate: u8,            // 1 B
    pub protocol_version: u16,    // 2 B
    pub address: String,          // 1 + up to 64 B, e.g. "203.0.113.7:30120" or "[2001:db8::1]:30120"
    pub region: String,           // 1 + up to 16 B, an operator-chosen free string, shown in the browser
    pub tags: Vec<String>,        // 1 + up to 8 x (1 + 16) B
}
```

Fixed fields 32 B; with a typical 20-byte address, an 8-byte region and no tags: **≈ 65 B of payload**, about
260 B with everything at its longest. The digest of the info document is not in it: only a registration changes
that document, and the services hash it then. Budget 512 B as the cap and reject longer (`413`).

Arithmetic at 2 000 listed servers, the initial target:

- 2 000 / 30 s = **66.7 heartbeats/s**; one signed body of 320 B plus ~80 B of HTTP/2 headers and framing on a
  keep-alive connection ≈ 400 B per request → 26.7 KB/s ≈ **2.3 GB/day ≈ 69 GB/month** of ingress.
- Database: 66.7 single-row `UPDATE`s/s against a table of 2 000 rows, indexed on
  `last_heartbeat_at`. That is two orders of magnitude away from what one PostgreSQL instance handles, so the
  heartbeat is nowhere near the first bottleneck; verification (one Ed25519 verify ≈ tens of microseconds) is
  likewise far below the `2 × cores` line.
- At 20 000 servers the same figures scale linearly (667/s, 690 GB/month, 0.67 MB/s) and still fit. Beyond
  that, sweep-and-host sharding is Later work (ADR-0035, open question 6). The v1 supported envelope is
  the 2,000-server target; 20,000 is measured headroom (M8-010), not a promise — browse is the likelier
  first wall (20,000 listings × 230 B = 4.6 MB scanned per unfiltered query path, §7), which is why
  ADR-0035's triggers name browse p99 and listed-server count, not heartbeat rate.

The response is a small `bitcode` `HeartbeatAck { listed: bool, license: LicenseState, next_interval_s: u16,
signing_keys: Option<KeyList> }`, so revocation and interval changes reach the server without a deploy.

### 6.3 Delisting

- A heartbeat never puts a server back on the list. `listed: false` with an active license tells it to register
  again.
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
   relay) but it is counted per server and surfaced in the abuse metric. It is a metric only — an
   earlier draft delisted after three sightings, which punishes exactly the relay/NAT-shaped servers
   the note describes; no counter column exists and none is added (M8-006 resolved).
4. `sequence` must move forward, so a captured heartbeat cannot be replayed to fake a live server.
5. Name and region are the operator's own strings; the browser marks nothing as "official". There is no
   verified-name tier in v1 (open question 7). The reserved-name refusal at registration (§6.1) is the
   only name control; it does not make any listed name trustworthy.
6. A captured license certificate is worthless alone: registration must be signed by the identity key
   the certificate binds (§5), and the private half never leaves the server. Certificate replay is
   therefore a non-attack — the presenter would still need the key, at which point they are the operator.
7. **Player counts are self-reported.** The heartbeat's `players_online` is the operator's number; the
   services cannot observe a game session (property 1) and do not pretend otherwise. Bounds that exist:
   a capped license (`max_players != 0`) refuses counts above the cap at heartbeat and refuses ticket
   mints at the cap (§4); a count that jumps by more than the cap headroom between heartbeats, or sits
   permanently at a round suspicious maximum, increments an `implausible_count` metric. Repeated
   implausibility flags the listing for moderation (item 8). Fake counts buy a server a higher browser
   sort position and nothing else — players still discover the truth by joining — so the control is
   proportionate: flag, review, delist, not a verification protocol.
8. **Listing moderation** (M8-023): players report a server (`POST /v1/server-reports`, authenticated,
   5/day per account initial — derivation: a genuine mass-report of one abusive server needs a handful
   of accounts, not hundreds; the cap stops report-spam brigading). Reports store reporter account id,
   server id, category (`impersonation | abusive_name_or_tags | fake_counts | other`), free text ≤ 512 B,
   timestamp; retention 90 days (§10). Thresholds (initial): 5 distinct reporters in 7 days flags the
   listing (browser shows it with a "under review" marker? No — v1 hides flagged listings from browse
   until reviewed, because a flagged impersonation server is exactly the one players must not be sent
   to meanwhile); an operator (project admin token, §5) clears the flag, delists, or revokes the
   license — revocation is the takedown of last resort and also kills ticket minting, which delisting
   alone does not (§5). Listing moderation state is a column (`listing.server.moderation`: 0 ok,
   1 flagged, 2 delisted-by-moderation), never exposed in browse responses beyond presence/absence (§7).

What M8-023 built of items 7 and 8:

- A count above the cap of the license is refused, not lowered. A rise of 32 players or more that is also
  at least half of the server's size increments `sixm_services_implausible_counts_total`. That is only a
  metric: it does not flag the listing, because a server that restarts fills up as fast. A count that
  stays at a round maximum is not looked at.
- A report names the server by its `server_key`, which the browser shows, and needs a verified email.
  Reports of one account count once. Reports from before the last decision do not count again.
- `GET /v1/server-reports` (admin token) lists the open reports, 100 at most, those of flagged servers
  first. `POST /v1/servers/{id}/moderation` with `clear` or `delist` decides.
- The operator is not told that the server is hidden, and the launcher has no button for a report yet.

The launcher trusts listings because it reaches the services over TLS, with a certificate that the
system trusts; it does not need a per-listing signature (`launcher.md`).

### 6.5 Developer-mode and revoked servers on the list

Neither appears: a developer-mode server cannot register (no certificate), and a revoked one vanishes
from browse at once (§5 effects a–b) while its own delist-and-fallback completes at its next heartbeat
(effect c). A revoked server that still has more than 8 players connected keeps them, refuses new
joins (§5), and the count-down to the cap is the operator's problem to manage; the server logs the numbers.

## 7. Server browser API

The launcher reads the browser ([launcher.md](launcher.md)); the in-game browser (M7) shows the page the
launcher already fetched, because no services call leaves the game process ([security.md](security.md) §7.2).
Full endpoint list in the implementation plan, part 3. Semantics:

- `GET /v1/servers` returns a page of listings, 50 per page: `page` from 0, filters `region`, `tag`,
  `protocol` and `name` (a part of the name, in upper or lower case), and `sort` by `players` (the default) or
  by `name`. **Only servers whose heartbeat is younger than 90 s and whose license is active and bound to the
  key that registered.** The answer says whether another page follows, not how many there are.
- `GET /v1/servers/{server key}` returns the detail document: the `info` JSON the server publishes (at most
  1 KiB) and its digest. A client that sends the digest back as `?digest=` gets `204` and no body while the
  detail is the same. The server is named by its public key, because its id is the id of the license, which
  nobody else is told.
- Both answer in `bitcode`; `?format=json` is there to read an answer by eye.
- Size: one listing encodes in ≤ 230 B (name 64 + address 64 + region 8 + two counts 4 + protocol 2 + tags 32
  + last seen 8 + public key 32, and their lengths; 225 B measured). A page of 50 is ≤ 11.5 KB (10.2 KB
  measured), 12 KB with framing. 500 launchers polling every 30 s is 16.7 requests/s × 12 KB = 200 KB/s ≈
  17 GB/day ≈ 530 GB/month (initial). A region of 16 characters and eight tags of 16 are allowed and make a
  listing longer than that.
- Field visibility is a privacy decision: a listing exposes name, address, region, tags, counts, protocol
  version and the server's **public** key. It never exposes the operator's email, the license id, the source
  IP, or the retry/abuse counters.

## 8. Rate limits and abuse controls

Numbers are per instance, in memory, keyed by `(route, key)` with the token bucket of `sixm-security`: a
limit of 5 per 15 min admits five at once and gives one back every three minutes. One layer in front of all
routes charges the address of the socket peer (the /64 for IPv6), and a handler charges an account or a server
once it knows who asks. `X-Forwarded-For` is never read: TLS ends in the process, so there is no proxy to
trust, and anybody else can write the header.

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
| `POST /v1/server-reports` | 5/day per account, 20/day per IP | §6.4 item 8: enough for a genuine report, too slow to brigade |
| `POST /v1/reports/diagnostics` | 5/h and 10/day per account (§8.1) | a human files a handful of reports; the cap is what stops the upload endpoint becoming free storage |
| `GET /v1/servers*` | 60/min per IP | two per second is faster than any UI refresh |
| every route | 300/min per IP, plus the argon2 semaphore of 2 × cores | the global backstop; the semaphore is what actually stops a hash-flooding login storm |

Responses: `429` with `Retry-After`, never a silent drop — with one deliberate exception below.
Counters are per instance; v1 is single-instance (ADR-0035), and a multi-instance deployment must move
them to a shared store first (M9-012 trigger). Additional controls: account lock after 10
consecutive failures (15 min, exponential to 24 h), the login response is identical for "no such account" and
"wrong password" (and takes the same time: hash a dummy when the account is missing), uniform error bodies,
request body caps (1 KiB on auth routes, **512 B on heartbeat** — the §6.2 cap; an earlier "4 KiB"
here disagreed with §6.2 and with M8-006, and 512 B is the number both designed to), and all auth responses carry
`Cache-Control: no-store`.

Keying details that the table above glosses over:

- **Refresh is keyed by the session the presented token belongs to**, read from its row. A key made from the
  token itself would never fill up: each refresh replaces the token, so every request would start a new
  count. The limit is charged before the token is used up, so a client that is refused can come back with it.
  A token without a row costs only the address its share of the global limit.
- **A server is charged only for a message that is new.** An old one is refused by its sequence first, so
  that somebody who sends a captured heartbeat again cannot use up the limit of the server.
- **A login is charged to the presented address**, in lower case, whether it has an account or not, so the
  limit does not tell which addresses exist.
- **Password-reset requests never reveal existence and never drop visibly.** `POST /password-resets`
  always returns `202`; over-limit requests (per IP 10/h; per presented-email hash 3/h) return the
  same `202` and simply send no mail (logged as `reset_limited`). A visible `429` on this route would be an
  enumeration oracle — "limited" implies "exists" — so this is the one silent drop in the table,
  and it drops mail, never the response. The same uniform-`202` rule covers registration duplicates
  (F1). The answer does not wait for the lookup and the mail, so its time tells nothing either.

The lockout trade-off is stated plainly: an attacker who knows a victim's email can lock the victim
out by failing 10 logins repeatedly. That is accepted in v1 (the alternative — no lockout — invites
unbounded guessing; the IP limit 30/h and the mail-sent reset path bound the damage), and the unlock
path is the password reset, which needs the mailbox anyway. See [security.md](security.md) §9b.

Denial of service on the services themselves (beyond per-route buckets): request timeout 5 s
(initial, §3 config), header count/size caps at the HTTP layer, heartbeat verification ordered
cheapest-first (body cap → license lookup → signature → sequence), and the argon2 semaphore as the
memory backstop (§3). Volumetric floods are a hosting problem, not an application one
([security.md](security.md) §1) — but nothing in this section may make one cheaper to mount.

### 8.1 Diagnostics report upload

`POST /v1/reports/diagnostics` (M8-021) exists because M5-008/LAUNCHER produce a log zip and say
"nothing is uploaded in v1; M8's report endpoint is a separate explicit action" — with no M8 issue
designing it. This section is that design; the upload is a deliberate new behaviour, not an accident
of the export action.

- **Explicit user action only.** The launcher's export writes a local file (M5-008). Upload is a
  separate button, separate consent text naming what is in the zip, separate code path. No automatic
  or crash-triggered upload in v1.
- **Auth.** Access token required (an anonymous endpoint at 100 MB is a free file host). The uploader
  account id is stored with the report; reports are fetchable only with the §5 admin token.
- **Caps.** Zip ≤ **100 MB** (the observability.md §8 export cap — one number, not two), 5/h and
  10/day per account, 500 MB stored per account (initial; at a median report of a few MB this admits
  ~100 reports per abuser before it binds, and at 10/day/account the daily cap binds first, which is
  the point). Bodies over cap: `413`, nothing stored.
- **Server-side hygiene** (the launcher's privacy pass is not trusted): reject anything that is not a
  zip with a `manifest.txt`; scan text entries for credential-shaped patterns (`token=`, `password=`,
  `license_key=` in every form the launcher's privacy pass knows, bearer tokens) and reject with a static
  error naming the pattern class, storing nothing. A value the launcher replaced with `<redacted>` is fine.
  32 bytes in base64 are not a pattern: the public key of a server looks the same. An entry is text unless it
  ends in `.dmp` or `.sixmrec`; one over 32 MiB, over 200 MiB together or over 1,000 entries is no report. Minidumps are binary and unscannable — the report records that a
  dump was present, and the launcher's pre-upload warning (M5-008) is the control for it; the
  services store it with the same admin-only access and the same retention.
- **Storage and retention.** The folder `reports_dir` of the services; without one, the route answers `404
  reports_not_taken`. One file per report id (UUID), readable by its owner only, and a metadata table (account,
  bytes, created_at, number of files, whether there is a dump). An upload is `<id>.part` until it was scanned
  and has its row; what a killed process left of that is deleted at the next start. **Deleted after 30 days** (§10);
  a retention job from M8-016's family (M8-021 scope). No public download, no presigned URLs in v1.
- **Failure behaviour.** Fail closed: auth failure, oversize, or scan hit ⇒ nothing stored, static
  error (`over_100_mb`, `over_500_mb_stored`, `not_a_report`, `token_in_report` and the like), audit line with account id and reason class, never the file name the client sent.

## 9. Secrets and client exposure

[D7](../bootstrap/00-context.md): secrets never reach the client. Concretely, what each party may hold:

| Secret | Services | Server operator | Launcher / client |
|---|---|---|---|
| Argon2id password hash | yes | no | no |
| Refresh token (hashed) | yes | no | the plaintext, for its own session |
| Services Ed25519 signing key | **only here** | no | never (public keys only) |
| License key secret | hash only | yes, shown once | no |
| Server identity private key | never | yes, on disk | no |
| Join ticket | mints it, stores nothing (no nonce record) | receives it as a bearer artifact | the launcher requests it; the launch file carries it to the game process |
| Player session token | mints it | **never sees it** | the launcher holds its own; never the game process |

Rules that follow: no endpoint returns another account's data; the license key is displayed exactly once and
stored as a hash; tokens and emails never appear in logs (the `tracing` layer redacts the `Authorization`
header and the `token` field by name, and a test asserts it); mail outbox payloads hold a live secret
only until send, at which point the worker clears `payload` in the same transaction that stamps
`sent_at`, or gives the mail up (M8-011/M8-016 — a sent verification secret sitting in `mail_job` for an hour is a credential
at rest with no owner); error bodies are static strings with no echoed
input; resource signing keys are the server's, unrelated to these keys ([scripting.md](scripting.md)).

## 10. Data retention and privacy

Initial, tune in M8 step 17. The services hold no game data and no publisher data ([R5](../bootstrap/00-context.md)).
A pass in `retention.rs` enforces the table, once at the start of the services and then every hour, so data goes
up to an hour after its time.

| Data | Retention | Note |
|---|---|---|
| Email, password hash, display name | while the account exists | needed for login and reset |
| Verification and reset secrets | one hour after use, else 24 h / 30 min | hashed at rest; good for one use |
| Session row with the refresh token hash | 30 days after it was made, also when it was rotated or revoked | a used hash that comes back is how a copied token is found, and the chain is revoked |
| Access token | never stored | self-contained |
| Client IP on a session | truncated to /24 (IPv4) or /64 (IPv6) at write, gone with the row after 30 days | abuse attribution without a full address trail |
| Heartbeat source IP | truncated; only ever the *last* observed value, overwritten each heartbeat; cleared 7 days after the last heartbeat of a server that left the list | there is no history to retain — a live row's observed IP is current operational data, and "nulled after 7 days" on a live row would be overwritten 30 s later (M8-016 wording corrected to this) |
| Operator email on a license | while the license exists; the license row itself is kept after revocation for audit, email nulled 30 days after revocation | the column needs a rule or it has none (M8-004/M8-016 asked); audit keeps ids and dates, not addresses |
| Diagnostics reports (§8.1) | 30 days, then deleted with metadata | user-submitted logs; the shortest life that still allows a support conversation |
| Server reports (§6.4 item 8) | 90 days | enough for a moderation backlog; reporter account ids are personal data on the same clock |
| Ban entries (§4.1) | on the operator's server, not the services | expiry is the operator's field; the services hold nothing to retain |
| Heartbeat history | not stored | one row per server, overwritten |
| Account deletion | `DELETE /v1/account`: sets `disabled_at` and ends every session; 30 days later the account goes for good, with its sessions, codes and mail | so a mistaken deletion is recoverable, by clearing `disabled_at` by hand in v1. An account that an operator disables by hand goes after 30 days as well |
| Mail that was sent or given up | 30 days | the row has the address; the code in it is cleared at once |
| Server metrics and logs | 30 days | operational, not personal |
| Email sent through the provider | the provider's retention, set to its minimum | the address and message body leave our servers; the provider is a data processor, named on the privacy page |

No third-party analytics, no ad identifiers, no fingerprinting; the launcher ([launcher.md](launcher.md))
sends nothing the services did not ask for. A data export and a privacy page are release-blocking and are
owned by M8-022 (§13) — code (the export) plus documents (the pages), neither of them optional.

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

The code is public ([ADR-0040](decisions/0040-noncommercial-license.md), [ADR-0009](decisions/0009-server-licensing.md)), so
this is a description, not a defence. The license forbids commercial use without an agreement, for a fork
as well; that is for a court, and nothing here depends on it.

**A fork can:**

- Remove or raise the 8-player cap. It is one constant in `sixm_security::admission`.
- Run without the services entirely, and implement its own accounts, its own master list and its own browser;
  the crate boundary (`sixm-security::services`) is where its code would go.
- Run unlisted with any number of players, and patch its client to ignore its own lack of a ticket.
- Reuse SixM resources, the scripting API and the netcode for what is not commercial.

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
- **Keep a revoked license working.** Ticket minting and browser visibility stop at once; the
  server's own delist-and-fallback lands at its next heartbeat (§5).

**A licensed operator can** run a patched binary: a certificate names a public key, not a binary hash, and
a check of the binary can be patched out as well. The remedy is revocation, not verification. This
is the accepted residual risk of [ADR-0009](decisions/0009-server-licensing.md) and it is written here so it
is not rediscovered as a surprise.

## 13. Operations

Running the services is part of the deliverable, not paperwork after it (M8-022). V1 posture for a
two-person team, stated so nobody improvises it during an incident. The steps are in
[services-runbook.md](services-runbook.md), which also lists what is not done yet:

- **Monitoring.** Metrics from [observability.md](observability.md) §5, services instances additionally
  exporting: heartbeat handler p99 and 5xx rate, browse p99, argon2 semaphore saturation count and
  wait, mail outbox depth and oldest-job age, DB pool waiters, sweeper pass result, refresh-reuse
  revocations, ticket refusal counts by reason, diagnostics uploads accepted/rejected, listing
  moderation queue depth. Prometheus reads them at `GET /metrics` of `[services] metrics_bind`, an address of
  its own without a token; without the setting there is none. Logs: the §9 redaction rules apply to operational logs without exception.
- **Alerting (initial thresholds, in [`ops/alerts.yml`](../../ops/alerts.yml)).** Page-equivalent (the owner's
  phone; the tool is still open): heartbeat 5xx > 1 % for 5 min; DB unreachable 2 min; argon2 saturation
  > 50 events/5 min; mail queue oldest job > 1 h; disk > 80 %. Ticket everything else. An alert
  with no runbook line is deleted, not kept.
- **Backup and restore.** PostgreSQL: one `pg_dump` a day (`ops/backup.sh`), kept 14 days, **RPO 24 h, RTO 4 h**
  (initial — accounts and licenses are re-creatable painfully, listings re-register themselves, so
  the database is the asset; a day-old restore loses a day of accounts, which is stated on the
  privacy page, not discovered). A base backup with WAL archiving would lose less, and the RPO does not ask for
  it. **Restore drill**: `ops/restore.sh` restores into a new database and the M8-019 exit flow runs
  against it. That was rehearsed with test data only; "backups exist" without a drill is not a backup.
  Signing keys are backed up separately, offline, two copies (§3.3) — a database restore must never
  silently resurrect a retired `kid`.
- **Status page.** A static page ([`ops/status/index.html`](../../ops/status/index.html)) outside `sixm-services` (so a services outage cannot take its own
  status page down), updated manually in v1; the launcher's offline state (§7) is the in-band signal.
- **Incident response.** Severity by player impact (services down = no new joins/listings, running
  sessions unaffected — property 1 is the incident headline), one owner, one timeline log, comms on
  the status page within 1 h for sev-1. Post-incident note in the runbook with the
  timeline; repeated causes become issues, not lore.
- **Key-compromise runbook.** Services signing keys (both sets, §3.3): on suspected compromise,
  (1) publish a new `kid` per set and stop signing with the old, (2) ship/embed the new public keys —
  for auth keys this needs a launcher+server release, which is why the sets are separate and a
  license-key compromise does not also burn session trust, (3) force-rotate: license operators
  re-fetch certificates (old license `kid` stops verifying at the §3.3 deadline, accelerated by
  retiring it in a release), (4) treat every unexpired session/ticket artifact as forged and
  revoke all sessions (`POST /v1/sessions/revoke-all`). Admin-token compromise: rotate
  (§5), revoke licenses issued since the suspected window, audit `license` rows by `issued_at`.
  Update-signing and resource-publisher keys are other people's runbooks
  ([ADR-0027](decisions/0027-release-signing.md), [security.md](security.md) §9) — named here so the
  boundary is explicit.
- **Abuse, ToS, privacy page.** Release-blocking, owned by M8-022 (not "tracked outside this
  document" any more): acceptable-use terms for accounts and listings (the moderation ladder of
  §6.4 item 8 is the enforcement text), a privacy page naming every §10 retention row and the email
  provider as processor, a data-export duty satisfied by an admin-run export of the account's own
  rows (`POST /v1/account-exports`, v1; a self-service export endpoint is Later), and an abuse contact address. Account
  disabling for ToS abuse (§4.1) needs this page to exist before it is used on anyone. Drafts are in [`docs/legal`](../legal/).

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
    report.rs                upload, scan and storage of diagnostics reports
    retention.rs             the hourly pass that deletes what §10 says
    listing.rs               server registration, heartbeat verification, delisting, sweeper task
    browser.rs               browse and detail queries, pagination, filters
    mail.rs                  texts of the mails, outbox worker, and the provider's HTTPS API behind the `Mailer` trait
    rate_limit.rs            route limits, per-IP and per-account keying, the slots for password hashing
    migrations/
      0001_account.sql       account.* schema
      0002_session.sql       session.* schema
      0003_license.sql       license.* schema
      0004_listing.sql       listing.* schema
      0005_ticket.sql        index for the license lookup of a join ticket
      0006_mail.sql          when a mail is tried again, when a password changed
      0007_retention.sql     an operator address can go, index for old sessions
      0008_report.sql        report.* schema
  tests/
    account_flow.rs          register, verify, login, reset through the router
    signing_flow.rs          two signing keys in the set, retired kid refused, signing-keys endpoint
    session_flow.rs          rotation, reuse detection, revocation, expiry
    license_flow.rs          issuance, certificate, rotation, revocation
    ticket_flow.rs           minting gated by license state
    listing_flow.rs          register, heartbeat, delist, sweep, spoof rejection
    rate_limit_flow.rs       every route returns 429 at its limit and not before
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
      api.rs                                # the JSON bodies, which the services use too; the bitcode ones are in listing.rs
      client.rs                             # ServicesClient: blocking, base URL, rustls, error mapping (feature `services`)
      listed.rs                             # ListedServer: register, heartbeat, retry schedule, end of a license
    rate.rs                                 # Bucket and RateLimiter, injected clock
```

`sixm-server` gains three modules; it stays an app that wires crates (rule 6):

```text
apps/server/src/
  main.rs        # existing: args, config, wiring
  config.rs      # [license], [services], [admission] sections of server.cfg
  license.rs     # `--issue-license` subcommand; loads sixm-license.toml via sixm_security::license
  admission.rs   # builds sixm_security::admission::Admission, calls it on every join
  listing.rs     # the thread that registers and sends the heartbeats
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
                          ServerKeyMismatch, DeveloperOnly, LocalIdRequired,
                          Banned { reason: String, expires_at: Timestamp } }   // -> Rejection::Banned (0x14), §4.1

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
// As built: blocking (`ureq`), tokens as strings, and `ListedServer` around the last three calls.
pub struct ServicesClient { /* ureq::Agent, base url */ }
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
  locked_until      timestamptz NULL,
  password_changed_at timestamptz NULL           -- a login that began before it is refused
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
  template   text NOT NULL,                      -- verify_email, already_registered, password_reset,
                                                 -- password_changed, session_reused
  payload    jsonb NOT NULL,                     -- the code, until the mail is sent or given up
  attempts   smallint NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(),
  sent_at    timestamptz NULL,
  next_attempt_at timestamptz NULL               -- null once it is sent or given up
);

-- session.*
CREATE TABLE session.session (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  chain_id     uuid NOT NULL,                    -- the login all rows of a rotation come from; `session` in the token
  account_id   uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  refresh_hash bytea NOT NULL UNIQUE,            -- 32 B, SHA-256 of the 32-byte refresh token
  parent_id    uuid NULL REFERENCES session.session(id) ON DELETE SET NULL,  -- the row this one replaced
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_used_at timestamptz NOT NULL DEFAULT now(),
  expires_at   timestamptz NOT NULL,             -- created_at + 30 days
  revoked_at   timestamptz NULL,                 -- set by a rotation too: the token is used up
  client_ip    inet NULL,                        -- truncated to /24 or /64
  user_agent   varchar(128) NULL
);

-- license.*
CREATE TABLE license.license (
  id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  key_hash       bytea NOT NULL UNIQUE,          -- 32 B, SHA-256 of the 32-byte license key
  server_key     bytea NULL UNIQUE,              -- 32 B, Ed25519 public key; null until the first certificate
  previous_key   bytea NULL,                     -- 32 B, kept only during a rotation window
  previous_until timestamptz NULL,
  operator_email citext NULL,                   -- null 30 days after revocation
  status         smallint NOT NULL DEFAULT 0,    -- 0 active, 1 revoked
  max_players    integer NOT NULL DEFAULT 0,     -- 0 = uncapped
  issued_at      timestamptz NOT NULL DEFAULT now(),
  expires_at     timestamptz NOT NULL,           -- issued_at + 1 year
  revoked_at     timestamptz NULL,
  revoke_reason  text NULL
);

-- listing.*
CREATE TABLE listing.server (
  id               uuid PRIMARY KEY REFERENCES license.license(id), -- one listing per license, with its id
  public_key       bytea NOT NULL,               -- 32 B, the key that registered: it signs the heartbeats
  name             varchar(64) NOT NULL,
  address          varchar(64) NOT NULL,         -- signed; host:port, IPv6 in brackets
  region           varchar(16) NOT NULL,
  tags             text[] NOT NULL DEFAULT '{}',
  players_online   integer NOT NULL DEFAULT 0,
  max_players      integer NOT NULL DEFAULT 0,
  tick_rate        smallint NOT NULL DEFAULT 30,
  protocol_version integer NOT NULL,
  info             jsonb NOT NULL DEFAULT '{}',  -- capped at 1 KiB by the handler
  info_digest      bytea NOT NULL,               -- 16 B
  last_sequence    bigint NOT NULL DEFAULT 0,    -- monotonic guard against replay
  listed           boolean NOT NULL DEFAULT true,
  first_seen_at    timestamptz NOT NULL DEFAULT now(),
  last_heartbeat_at timestamptz NOT NULL DEFAULT now(),
  observed_ip      inet NULL                     -- truncated; mismatch is a metric, not an error
);
CREATE INDEX server_listed_heartbeat ON listing.server (last_heartbeat_at DESC) WHERE listed;

-- report.*
CREATE TABLE report.diagnostics (
  id         uuid PRIMARY KEY,                   -- the file is <id>.zip
  account_id uuid NOT NULL REFERENCES account.account(id), -- no cascade: the file has to go first
  bytes      bigint NOT NULL,
  files      integer NOT NULL,
  has_dump   boolean NOT NULL,
  created_at timestamptz NOT NULL
);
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

Heartbeat message: §6.2 (32 B fixed + strings, ≈ 260 B at most, 512 B cap). `HeartbeatAck`:
`listed u8, license_state u8, next_interval_s u16, signing_keys u8 + n × (u16 + 32)`.

API endpoints, `/v1`, `bitcode` bodies unless marked JSON, all over HTTPS with `Cache-Control: no-store` on
anything carrying a credential:

| Method | Path | Credential | Purpose |
|---|---|---|---|
| POST | `/accounts` | none | register; sends the verification mail |
| POST | `/accounts/verify` | 32-byte secret | mark the email verified (JSON) |
| POST | `/accounts/password-resets` | none | send a reset mail (JSON) |
| POST | `/accounts/password-resets/{secret}` | 32-byte secret | set the new password, revoke all sessions (JSON) |
| POST | `/sessions` | email + password | log in, return access + refresh |
| POST | `/sessions/refresh` | refresh token | rotate, return a new access token |
| POST | `/sessions/revoke` | access token | revoke this session |
| DELETE | `/account` | access token | soft-delete, then hard delete after 30 days; answers `recoverable_until` (JSON) |
| POST | `/licenses` | admin token | issue a license key (v1: manual) |
| POST | `/licenses/certificates` | license key | sign a certificate for a public key; rotate |
| POST | `/licenses/{id}/revoke` | admin token | revoke with a reason |
| POST | `/join-tickets` | access token | mint a 60 s ticket for one server key |
| POST | `/servers` | license certificate + identity signature | register or update a listing |
| POST | `/servers/{id}/heartbeat` | identity signature | heartbeat (§6.2) |
| POST | `/servers/{id}/delist` | identity signature | leave the list until re-registration |
| GET | `/servers` | none | browse: page, filters, sort |
| GET | `/servers/{server key}` | none | detail, `204` when `digest` matches |
| POST | `/server-reports` | access token | report a listing (§6.4 item 8) |
| POST | `/reports/diagnostics` | access token | upload a diagnostics zip (§8.1); `201` with `report_id` (JSON) |
| GET | `/reports/diagnostics/{id}` | admin token | the zip |
| GET | `/signing-keys` | none | current `kid` → public key, both sets (§3.3), for rotation recovery |
| GET | `/healthz` | none | liveness and migration state, no version detail |

`sixm-server` config additions:

```toml
[license]
path = "sixm-license.toml"        # missing file means developer mode; the log says why

[services]
enabled = true                    # false = offline/LAN mode, no registration and no heartbeat
base_url = "https://services.sixm.example"   # no default; https:// unless it is this machine
request_timeout_ms = 5000         # initial; a failed heartbeat is tried again after 5 s, 15 s, then every interval
name = "My server"                # without a name and an address the server is not on the list
address = "203.0.113.7:30120"
region = "other"
tags = []

[admission]
mode = "auto"                     # auto | licensed | developer | offline; the order is in §5
join_secret = ""                  # not built: `Hello` has no field for it
```

### 4. Flows

**F1 — Register, verify, log in.**

1. Launcher `POST /accounts` with email, password, display name. Services validate the format, check the
   per-IP limit, check the email is unused, hash with argon2id under the semaphore, insert the account
   unverified and a `mail_job`, and return `202` with no distinction between "created" and "already exists"
   beyond the email the user typed.
2. The mail worker sends the 32-byte secret as a code of 64 hex digits, to paste into the launcher: there is no
   web page a link could open. A mail gets five attempts, 1, 5, 30 and 120 minutes apart, or later if
   the provider says so with `Retry-After`; every attempt has the same `Idempotency-Key`.
3. `POST /accounts/verify` sets `email_verified_at`. The secret is consumed.
4. `POST /sessions` with email and password: verify the hash, reset `failed_attempts`, mint a 15-minute access
   token and a 30-day refresh token, store only the refresh hash, return both plus `expires_at`.
5. The launcher keeps the refresh token in the OS credential store and the access token in memory
   (`sixm_security::services::Session`). On Windows that is a generic credential called `SixM <address of the
   services>`, for this user on this computer. Without a store (Linux until M10-009) the session ends with the
   launcher. The answer says how long the access token lasts (`access_expires_in`), so a wrong clock of the
   player does no harm: 5 minutes before the end the next request gets a new pair first. `401` for the refresh
   token means a new login; no answer means nothing, and the launcher asks again later.

Failure cases: weak password or bad email → `422` with a field list; duplicate email → same `202` as success
plus a "this address is already registered" mail to the existing account (no enumeration oracle); unverified
login → `403 EmailNotVerified` and a fresh verification mail at most once per hour; wrong password → `401`
after the same dummy-hash delay, `failed_attempts += 1`; ten consecutive failures → locked 15 min, doubling
to 24 h; mail delivery down → the account still exists and verification is retryable, the job stays queued;
argon2 semaphore saturated → `503` with `Retry-After: 1`.

**F1b — Reset a password.** `POST /accounts/password-resets` with the address answers `202` at once. If the
address has an account, a mail brings a code that is good for 30 minutes and works once.
`POST /accounts/password-resets/{code}` with the new password sets it, ends the lock, uses up every other
reset code, revokes every session, and tells the owner by mail. An unknown, used or old code is `400`.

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
2. The launcher requests a ticket. Services check the access token and that its session was not ended since,
   the license is `active` and has the requested key as its `server_key` (or as `previous_key`, during a
   rotation), and `max_players` is not reached by the last heartbeat of a server that is on the list; mint the
   ticket with a fresh nonce. This is the only services call on the join path, and the game process makes none
   ([security.md](security.md) §7.2).
3. The launcher writes the address and the ticket to the launch file; the game process connects and the
   handshake carries the ticket (`networking.md` owns the message).
4. The server verifies: signature and `kid` in the embedded set, `expires_at > now` with 10 s skew allowance (§3.3),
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
| 15 | `rate_limit.rs` on every route plus the argon2 semaphore | M8 | S | 9, 13 |
| 16 | `sixm-security::services` client and `sixm-server` licensed mode: register, heartbeat task, admission via tickets, dev fallback | M8 | M | 4, 12, 13 |
| 17 | Retention jobs: IP truncation and nulling, soft-delete purge, expired secret cleanup | M8 | S | 9, 11 |
| 18 | Signing-key rotation: publish, embed, `GET /signing-keys`, runbook in this document | M8 | S | 6 |
| 19 | Launcher account, browser and connect UI against these endpoints | M8 | M | 9, 14, 16 |
| 20 | Per-server ban list: store, admission check, console commands; script API when `players.ban` lands (§4.1) | M8 | M | 3, 4 |
| 21 | Diagnostics report upload: endpoint, scan, storage, 30-day deletion (§8.1) | M8 | M | 9, 15 |
| 22 | Listing moderation: flags, reports, takedown ladder (§6.4 item 8) | M8 | M | 13, 14 |
| 23 | Operations: monitoring/alerting wiring, backup + restore drill, status page, runbooks (§13) | M8 | M | 6, 16, 18 |

Steps 1–4 are the M3 "dev auth mode" path: no services, no license, cap 8, and the token and admission
primitives that M4 reuses for reconnect identity.

### 6. Tests

| # | Unit | Integration | Load / manual |
|---|---|---|---|
| 1 | sign/verify round trip, tampered byte, wrong `kid`, unknown `kid` | — | — |
| 2 | encode/decode all three types, truncated and over-long input rejected, bit-exact fixture checked in | — | — |
| 3 | cap boundary at 8 and 9, expired ticket, wrong server key, nonce reuse, ticket clock skew 9/11 s (§3.3), ban-list hit returns `Banned` | ticket from a fake signer end to end | — |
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
| 15 | bucket refill with an injected clock, key extraction, `X-Forwarded-For` ignored | every route returns 429 at the documented limit | 1 000 rps of `/sessions` from one IP stays bounded |
| 16 | — | licensed server against a real services instance on localhost: register, heartbeat, admit a player, revoke, fall back to developer mode | services killed mid-session: players stay, server unlists, recovers |
| 17 | retention boundaries with an injected clock | rows nulled and purged as documented | — |
| 18 | two keys in the set, old still verifying until retired | `GET /signing-keys` matches the embedded set | — |
| 19 | — | launcher connect against a local services instance | manual: cold start to in-game |

The heartbeat load test is the one benchmark this document owns (D15 is silent on the services, so the budget
is defined here): 2 000 servers, 30 s interval, 30 minutes is 120 000 heartbeats, 66.7/s. Pass criteria: p99
handler latency < 50 ms, no 5xx, memory flat, database CPU < 25 %, and the sweeper marks nothing stale.
Second run at 20 000 servers (667/s) records the ceiling for the M9 capacity note (M8-010 owns that
run and the recorded numbers). The driver is M8-010's in-process router test; an earlier draft of this
paragraph asked `sixm-bot` for a `--fake-servers N` mode, but no bot module owns HTTP load and the bot
links a fake game it would not use here, so that request is withdrawn (M8-010 notes it).

**Measured** on 2026-12-23 with `cargo test -p sixm-central --test loadtest -- --ignored --nocapture`: an Apple M3
with 8 cores, PostgreSQL 16 in a container on the same computer, the services **not optimized**, one minute
for each run, 500 browsers at 2 pages/min next to the heartbeats.

| | 2 000 servers | 20 000 servers | Limit at 2 000 |
|---|---|---|---|
| Heartbeats | 4 000, 66.7/s | 40 000, 667/s | |
| Heartbeat p50 / p99 / max | 1.9 / 4.3 / 31 ms | 0.9 / 2.7 / 65 ms | p99 < 50 ms: pass |
| Page p50 / p99 / max | 9.2 / 11.4 / 29 ms | 36 / 40 / 45 ms | p99 < 100 ms: pass |
| Answers that are not `200` | 0 | 0 | 0: pass |
| Servers lost from the list | 0 | 0 | 0: pass |
| Memory, services and driver | 15 to 16 MiB | 31 MiB | flat: pass for a minute |
| Rows written | 67/s | 660/s | |
| CPU of the database, of one core | 15 % | 66 % | < 25 %: pass |

At 20 000 servers nothing breaks. The browser is what would first: a page reads every listed server, so its time
and most of the CPU of the database grow with the list, while a heartbeat takes as long as before. The run of
30 minutes (`SIXM_LOADTEST_SECS=1800`) is still to be done by hand.

**M8 exit run.** The half without the launcher and the game is one test, `cargo test -p sixm-central --test
exit_run`, over HTTP against real services and a database. Each part of the criterion in
[milestones.md](milestones.md) and where it is checked:

| Criterion | Checked by |
|---|---|
| A player registers and logs in | `exit_run`: account, code from the outbox, login, refresh |
| They see a licensed server in the browser | `exit_run`: one server on the page, with its key |
| They join it with a join ticket | `exit_run`: a ticket of 163 bytes, admitted once and refused the second time |
| A server without a license is capped at 8 | `exit_run`: the eighth player gets in, the ninth does not |
| It is absent from the list | `exit_run`: no license, no ticket; `browser::tests::unlicensed_absent` |
| A revoked license delists within one heartbeat | `exit_run`: off the page and no ticket at once, "revoked" in the answer to the next heartbeat, then developer mode |

Not done: the run by hand with the launcher and the game, its two times with a stopwatch, and the search for
credentials in the logs of it.

### 7. Spike dependencies

- **M1 spike 6 (outbound networking from the DLL under larp, R3).** No services call is made from the game
  process: the launcher requests the join ticket ([security.md](security.md) §7.2), so spike 6 only has to
  cover the QUIC session between the client DLL and the game server. **If that fails:** the launcher opens a
  loopback IPC channel and relays the session, the same relay [launcher.md](launcher.md) describes for its
  connect target; it is no longer on the ticket path. That is an ADR plus one step in M8 (open question 9).
  **Result:** the relay is not needed. The DLL reaches a LAN server directly under larp-amd, ReVictory and
  vodka-rdna; larp is not measured ([networking.md](networking.md) §2.3). HTTPS would use the same
  `ws2_32` path, but it was not tested and v1 does not need it.
- **Hosting and TLS: resolved (open question 1).** TLS terminates in-process with `rustls`; there is
  no reverse proxy and `X-Forwarded-For` is never trusted. Production packaging of the services
  (binary, systemd unit, TLS/ACME wiring, database provisioning) is M10-010, not an M8 hosting
  decision; nothing in M8 depends on it.
- **Nothing else in this document waits on a spike.** The services run on a machine with no game and no
  runtime layer, so M8 can proceed in parallel with the M1–M7 critical path.

## Open questions

1. Hosting and TLS: resolved. TLS terminates in-process with `rustls` and ACME certificates; no reverse proxy, so
   `X-Forwarded-For` is never trusted. One binary, fewer moving parts for a two-person team. Launchers and
   servers check that certificate with the roots of the operating system, as for the updates.
2. Email delivery: resolved. An external transactional email provider through its HTTPS API; SixM runs no
   mail server. The provider sits behind the `Mailer` trait, so a fork can plug in its own. The one
   that is built in posts JSON the way Resend takes it: `mail_provider_endpoint` (`https://` only),
   `mail_from`, and the key in the variable that `mail_api_key_env` names. Without an endpoint, mail waits
   in the outbox. Still open: the choice of the provider, and a sending domain with SPF and DKIM.
3. **Where the services code lives.** Resolved by [ADR-0024](decisions/0024-central-services-crate.md).
4. Who may obtain a license: resolved. v1 keys are issued manually by the maintainers over the admin API;
   self-service is Later and needs its own abuse design.
5. Revoked license with more than 8 players: resolved. Connected players stay, new joins are refused, nobody is
   kicked. Enforcement lives in the services (D9); punishing players for an operator's revocation buys nothing.
6. Rate limiting and heartbeat capacity beyond one instance: resolved for v1 by
   [ADR-0035](decisions/0035-single-instance-services-v1.md). Counters are in-process; the supported
   envelope is the §6.2 target (2,000 listed servers) with headroom measured to 20,000 heartbeats
   (667/s) plus browse at 500 launchers/30 s in M8-010. Multi-instance (shared rate-limit store,
   sharding) is Later, entered only when an M9-012 trigger fires — see ADR-0035 for the triggers and
   the arithmetic. ADR-0014 now carries this as L11 (multi-instance central services), matching
   ADR-0035: a deployment scale-out of `sixm-services`, not a split of one world across processes (L8).
7. **Verified names and listing trust (Later).** Nothing marks a listing as "official" beyond the license
   gate. Is a verified-name tier wanted, and on what evidence?
8. Ban portability across servers: resolved. Bans are per-server, operator-owned, stored on the
   server (§4.1, [ADR-0034](decisions/0034-per-server-bans.md), M8-020). No shared/global list in v1;
   the services only disable accounts for ToS abuse of the services themselves. Operators never see
   account data beyond the `AccountId` their server already logged from a ticket (§7, §10).
9. **Client-side outbound networking under larp (M1 spike 6).** Resolved for the services: the launcher
   requests the join ticket ([security.md](security.md) §7.2), so no HTTPS call leaves the game process and
   the ticket relay described in part 7 is not needed. The QUIC session itself also works without a relay
   (spike 6, [networking.md](networking.md) §2.3).
10. **Developer-mode local ids (M3).** Proposed: client-generated, stored in the client config dir, unsigned,
    optionally protected by a shared `join_secret`. Signing them with the server's identity key would make
    them unforgeable but still local. Needs the owner's call before step 3.
11. Signing-key rotation overlap: resolved in §3.3. Two purpose-separated sets (auth, license);
    auth kids retire last-issuance + 15 min + 1 day grace, license kids retire when every certificate
    they signed has expired or been re-signed + 1 day. A single shared set with a 1-day overlap was
    wrong for 1-year certificates and is withdrawn. M8-015 confirms the constants against the code.
12. **Handshake field name.** Resolved: `Hello` carries the join ticket ([networking.md](networking.md)).
