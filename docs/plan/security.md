# Security

Threat model and the controls that answer it. Decisions live in
[ADR-0007](decisions/0007-security.md) (client never trusted) and [ADR-0009](decisions/0009-server-licensing.md)
(licensing in the services, developer mode in the binary); this document does not restate them.
Token and ticket formats are defined here; the transport is [networking.md](networking.md), the
sandbox and capability list are [scripting.md](scripting.md), the origins and CSP are
[ui.md](ui.md), update signing is [launcher.md](launcher.md) and [ADR-0027](decisions/0027-release-signing.md).

The one sentence to keep in mind: **SixM is a system where a player's machine and a server
operator's machine run each other's code, and neither is trusted by the other.** The controls are
built around that symmetry.

## 1. Scope

In scope: the four attackers named in [B §1](../bootstrap/B-architecture.md) — malicious client,
malicious server, malicious resource, compromised central service — and the controls that stop each
from crossing a boundary. Also in scope: what a *fork* can do, because the code is GPL
([ADR-0004](decisions/0004-license.md)).

Out of scope for v1, and documented as accepted risk instead (§13):

- Anti-cheat in any form — player-versus-player fairness, wallhacks, aim assist, memory tampering
  on the player's own machine ([ADR-0014](decisions/0014-later-scope.md)).
- Integrity of the layer and of the game image. A player who patches `larp` or the game can do
  anything; we do not detect it.
- Denial of service at the network edge (volumetric floods, QUIC handshake floods at line rate).
  Hosting-level mitigation, not application design.
- Resource content policy. SixM signs who published a package, not that it is safe to run.
- Confidentiality of a player's IP address from the server they join. The server, and the server
  operator, see it; so does every other platform of this kind.

## 2. Assets and trust boundaries

| Asset | Where it lives | Compromise means |
|---|---|---|
| Account password hash | `sixm-services` database (argon2id) | account takeover at scale |
| Session token | launcher memory and its credential store | act as that account against the services |
| Join ticket | session file, then one connection | join one server once, as one player |
| Refresh token | launcher's OS credential store | mint session tokens until revoked |
| Publisher signing key | the publisher's machine, offline | ship a malicious package under a trusted name |
| Update signing key | SixM release process, offline | ship a malicious client DLL to every player |
| License key | the server operator's config | list a server on the master list |
| Resource package bytes | server store, client cache | run code the publisher did not sign |
| The player's game process | the player's machine | read that player's memory and everything in that process |
| Server world state | the server | griefing one session; never other sessions |
| Server console and convars | the server | hold a server; read its secrets |

```mermaid
flowchart LR
  subgraph PM["Player machine - untrusted by the server"]
    LAUNCH["Launcher<br/>session token, pinned update keys"]
    SESS[("Session file<br/>address + join ticket")]
    GAME["Game process<br/>client DLL + sixm-host"]
    LUAC["Lua states<br/>one per resource"]
    CEFR["CEF frames<br/>one origin per resource"]
    LAUNCH -- "writes, single use" --> SESS
    SESS -- "read once" --> GAME
    GAME --> LUAC
    GAME --> CEFR
  end
  subgraph SRV["Dedicated server - untrusted by clients"]
    SERVER["sixm-server"]
    LUAS["Lua states<br/>one per resource"]
    STORE[("Resource store<br/>verified packages")]
    STORE -- "signed, verified" --> SERVER
    SERVER --> LUAS
  end
  subgraph SVC["Central services"]
    AUTH["auth"]
    MASTER["Master list"]
    LIC["Licenses"]
  end
  GAME -- "QUIC + TLS 1.3: ticket, events, snapshots, packages" --> SERVER
  LAUNCH -- "HTTPS: login, ticket, update manifest" --> AUTH
  LAUNCH -- "HTTPS: server list, server fingerprint" --> MASTER
  SERVER -- "HTTPS: heartbeat, verification keys" --> MASTER
  SERVER -- "HTTPS: license check" --> LIC
```

Three boundaries, three different rules:

1. **Game process ↔ server (mutually untrusted).** Everything on the wire is attacker-controlled in
   both directions. Controls are protocol-level: typed schema-validated events, server authority,
   signed resources, no secrets in either direction.
2. **Launcher ↔ services (trusted, if the services are not compromised).** TLS to the services, plus
   a pinned key for updates, so a compromised service cannot push a client DLL.
3. **Launcher ↔ game process (same user, semi-trusted).** The game process runs code chosen by the
   remote server, so it must not hold anything reusable. That is why the session token stays in the
   launcher and only a single-use ticket crosses into the game process (§7).

## 3. Trust model in one view

| Party | Trusted for | Never trusted for |
|---|---|---|
| Server | its own world state, its own resources, deciding ownership (D6) | anything a player sees, any player's identity claim |
| Client | simulating the entities it owns | positions, speeds, state changes, event contents, its own identity |
| Resource | nothing until it is granted a capability | Capabilities it did not declare, capabilities it declared but was not granted |
| Central services | issuing tokens and tickets, publishing the master list | signing resources, signing the client update, holding any server's private key |
| Launcher | acting as the user's agent toward the services | reading a client's game memory or a player's play |

## 4. Malicious client

**Capabilities.** Owns the machine. Owns the network path (it can speak QUIC by hand, replay
captures, set any byte it likes). Runs a modified `sixm-client.dll` if it wants to. Reads its own
process memory, including the client's keys. Cannot read another player's process or the server's
memory.

**Attacks.**

| Attack | Effect without a control |
|---|---|
| Send an event the resource never declared | drive arbitrary server Lua with an arbitrary payload |
| Send an oversized or deeply nested event | allocate unbounded memory, panic the decoder, or exhaust the tick |
| Flood events or snapshots | starve other players' updates, raise server CPU per player |
| Report a teleport, a speed above the game's, or a state change it does not own | griefing, duplication, position desync |
| Claim ownership of an entity it does not own | take over another player's ped, or a server-spawned vehicle |
| Replay a join ticket, or replay a captured event burst | join twice, replay an economic action |
| Hold a connection and never acknowledge | pin server memory for interest management |

**Controls.**

- **Declared, typed, validated events.** Every net event has a schema in the resource manifest
  (D7, [ADR-0018](decisions/0018-scripting-experience.md)). The server resolves
  `(resource, event name)` to a schema and validates the payload before any Lua sees it (§5.1).
  Undeclared names are dropped without a Lua call.
- **Rate limits with derived numbers**, per (connection, resource, event name), per connection, and
  per tick (§5.1 table).
- **Server-side bounds on every update** — speed, teleport, state transitions — with the caps in
  build data and snap-back instead of a kick (§5.2).
- **Ownership is granted, never claimed** (D6, [ADR-0006](decisions/0006-netcode-authority.md)). The
  client sends a *request* for an entity; the server grants it against distance, the interest set,
  the holder's lease, and the resource's capabilities.
- **Single-use tickets with a server-side redemption cache** (§7.2). Replay is a rejected handshake
  plus an audit record, not a second session.
- **Cheap checks first in the handshake**: ALPN and TLS, then protocol version, then the ticket, then
  the developer-mode player cap. A rejected client costs one packet, not any world state.
- **The connection is not the identity.** A session is bound to a `PlayerId` from the ticket; a
  second connection with the same `PlayerId` replaces the first only after the first is fenced out
  of the world.

## 5. Controls on the data path

### 5.1 Events

An event message is an envelope plus a payload:

```
message = declared_id : varint | payload_len : u16 | payload : [u8] | sequence : u32
```

The `declared_id` comes from the table the server assigns at join from the resource's manifest, so a
message never carries an attacker-chosen name. `sixm-proto` enforces
`payload_len <= MAX_EVENT_PAYLOAD` at decode, before any allocation: the cap is **1 KiB serialized,
32 fields, field names ≤ 64 bytes** — one protocol constant both sides compile in, so a decoder
cannot be driven to allocate more, and one number shared with the payload model in
[scripting.md](scripting.md) §8 instead of two that could drift. A resource may declare a smaller
`max_payload`; it cannot declare larger.

Validation order, cheapest first: length → declared id exists → rate bucket → schema decode → Lua.
A payload that fails decoding is dropped and counted; it never reaches a Lua call.

The limits below are [scripting.md](scripting.md) §10.1's, restated here because they are this
document's controls; that section owns the defaults.

| Subject | Limit | Derivation |
|---|---|---|
| One declared event, one client | the manifest `rate`, default **8/s**, burst `2 x rate` | A script that fires once per frame needs 60/s and declares it; the default suits chat-like events |
| All inbound events, one client | **64/s** sustained, **128** burst | Eight default-rate events at 8/s; a client cannot exceed it whatever its manifest declares |
| Payload | **1 KiB** serialized, 32 fields, name ≤ 64 B | The flat-record payload model; a bigger value belongs in a replicated state bag (8 KiB cap) or in `files` |
| Server CPU per event | 5 µs validate plus dispatch | 8 players x 64 events/s is 17 per tick x 5 µs = 86 µs, 2 % of the 4 ms scripting slice; M9 measures 64 players |
| Violations from one client | 64 rate or 16 schema rejections in 60 s -> disconnect | Room for a legitimate burst after a hitch, tight enough that a fuzzer trips it quickly |

A refused event is dropped without a reply — a reply is an oracle — counted, and logged at most once
per second per client, never once per event: an attacker-controlled log line is itself a denial of
service. The client applies the same buckets locally, so an honest client never sends what the server
would drop.

### 5.2 Ownership and movement validation

Caps live in build data (`sync` section), not in code, because they depend on the game
([ADR-0012](decisions/0012-game-builds.md)): `max_speed_mps` per entity class, `interaction_range_m`,
and the window length. Initial values:

| Value | Initial | Derivation |
|---|---|---|
| `max_speed_mps` for a ped | 12 | 100 m in 9.58 s is 10.44 m/s; +15 % for slopes and animation-driven bursts |
| `max_speed_mps` for a vehicle | 90 | 324 km/h, above any stock road vehicle in the class of game; **an assumption**, measured in M2 against the fastest vehicle on 1.0.2.1 |
| Position window | 1 s | At 30 Hz and a 100 ms RTT a client can legitimately batch three ticks in one message |
| Window slack | x2 | One lost snapshot round: a real client can send a second of movement twice in a row |
| Quantization tolerance | 0.05 m | Position resolution owned by [networking.md](networking.md); this is one step above it |

An update is rejected, not corrected, when `|delta position| > max_speed_mps * window * 2`. Rejection
means: the server keeps its own last accepted state, does not interpolate the rejected value, and
counts it. **Snap-back, not a kick**: the D1 exit test is 30 minutes with 2 clients and 6 bots, and a
legitimate client should show zero rejections; the policy needs real data before it can be punitive.
A disconnect follows only at a rate no legitimate client reaches (initial: 20 rejections in 60 s,
tune in M4 once the recorded session shows the distribution).

This validation lives in `sixm-sync`, not `sixm-security`, because provenance checking belongs with
the snapshot decoder and the crate order in `00-context.md` §5.2 puts `sixm-sync` below
`sixm-security`. Wire caps live in `sixm-proto` for the same reason: both ends must agree.

### 5.3 Capabilities

Deny by default, checked inside the generated host function, not in the Lua wrapper. The `Capability`
enum and the `GrantSet` live in `sixm-security::capability`; `wit/capabilities.toml` maps every WIT
function to the capability it requires, and [scripting.md](scripting.md) §3 owns both. Four rules make
the check unforgeable:

1. The effective set is `requested ∩ granted`, computed at resource load: a requested capability with
   no grant fails the start and prints the missing list, and a grant nobody requested is a lint
   warning. Fail closed, never "probably fine".
2. Every generated host function calls `grants.allows(CAP)` before touching an argument, so a new WIT
   function cannot be added without a capability tag — `cargo xtask codegen` fails otherwise.
3. Each Lua state owns its `GrantSet`. No API reads or mutates another resource's set, and no API lets
   Lua mutate its own; grants come from `server.cfg` (`grant`/`revoke`) and the developer-mode
   auto-grant only.
4. **Absence beats denial.** The strongest control is a function that does not exist: v1 has no
   `http.request` capability at all ([scripting.md](scripting.md) §6), so there is no primitive to
   exfiltrate a secret with, and no check that can be got wrong. Where a function must exist on both
   sides and behave differently, the two sides are generated as different functions with different
   capabilities, not one function that decides.

## 6. Malicious resource

**Capabilities.** Runs as Lua inside the server process, or inside the players' game processes. Is
a signed package — but signing says *who*, not *safe*. Can also be a legitimate package that a
compromised publisher account updated.

**Attacks and controls.**

| Attack | Control |
|---|---|
| Call a host function it did not declare | §5.3; the effective set is computed at load and immutable from Lua |
| Escape the sandbox through a host function that trusts an argument | capability check first, then argument validation; fuzzed (§8.1, R9) |
| Escape through the Lua VM or bytecode | stripped standard library, text chunks only, latest Lua patch release (R9, [ADR-0005](decisions/0005-scripting.md)) |
| Burn CPU and starve the tick | per-state instruction budget per tick through the instruction-count hook; a resource that exhausts its budget is suspended for the rest of the tick, and stopped after N consecutive violations |
| Allocate until the server OOMs | mlua memory limit per state; a state that hits the limit fails the call, and stops after N failures |
| Exfiltrate secrets over the network | absence in v1: there is no HTTP primitive to reach for ([scripting.md](scripting.md) §6, no `http.request` capability). Convars marked secret are never serialized to a client and are readable on the server only with `convar.read` |
| Read another resource's files or state | one store root per package, path resolution rejects `..` and symlinks; exports are the only cross-resource API and both sides declare them |
| Ship a UI page that talks to the internet | nothing but the package's own origin is reachable: every other scheme is aborted before the socket layer ([ui.md](ui.md) §2) |
| Act as the operator (change convars, stop other resources) | `convar.write`, `resources.manage` and `command.<name>` are separate grants, given in `server.cfg` per resource |

The CPU and memory limits are `sixm-scripting`'s numbers ([scripting.md](scripting.md)); security's
part is that exhausting them is a *stop*, never a degraded-but-running state, because a resource that
runs half its script is unpredictable.

## 7. Identity on the wire

Two credentials, deliberately different shapes. The point of the split (D7): **no reusable
credential ever reaches a game server or the game process.** The artifacts themselves are defined in
[services.md](services.md) §3.1; the field tables below are the security view of the same bytes,
and the byte counts are the ones that document derives.

### 7.1 Session token — launcher to services, 15 minutes

Fixed **115 bytes**. Fixed width so parsing allocates nothing and a wrong length is rejected before
any field is read.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | `version = 1` |
| 1 | 2 | `kid` — `u16` signing key id, so one release carries several public keys |
| 3 | 8 | `issued_at` — unix seconds |
| 11 | 8 | `expires_at` — unix seconds |
| 19 | 16 | `account` — `u128` |
| 35 | 16 | `session` — `u128`, the chain the refresh token rotates inside |
| 51 | 64 | Ed25519 signature over `bytes[0..51]` |

Lifetime **15 minutes**, refreshed at 5 minutes remaining: a stolen bearer token is worthless after
15 minutes while refresh traffic stays at one request per 10 minutes per player
([services.md](services.md) §3). Clock-skew allowance **60 s** on every expiry check — one number for
tokens, tickets and certificates; hosts are NTP-synced, a resumed VM drifts by seconds, and 60 s is
4 % of the shortest lifetime, so a skew allowance can never extend a credential's value by much.
Initial, tune in M8.

The refresh token is separate: 32 random bytes, 30 days, **rotated on every use with reuse
detection** — a rotated token presented again revokes the whole session chain, which is the theft
signal. It lives in the launcher's OS credential store (DPAPI on Windows; Secret Service or a `0600`
file on Linux, open question 5) and never reaches the game process.

### 7.2 Join ticket — launcher to server, 60 seconds, single use

Fixed **163 bytes**. It does not repeat the session token's shape: what a game server needs is a
proof for *this* server, and the cleanest such proof binds the ticket to the server's own identity
key.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | `version = 1` |
| 1 | 2 | `kid` |
| 3 | 8 | `issued_at` |
| 11 | 8 | `expires_at` |
| 19 | 16 | `nonce` — random, the redemption key |
| 35 | 16 | `account` |
| 51 | 16 | `session` |
| 67 | 32 | `server_key` — the target server's identity public key (§7.3) |
| 99 | 64 | Ed25519 signature over `bytes[0..99]` |

Lifetime **60 seconds**, minted by the services for one `server_key`, and verified **locally** by that
server against the embedded key set: no per-join round trip, so a server keeps accepting players while
`auth` is unreachable. The ticket names no protocol version — `protocol` is checked in the `Hello`
that carries the ticket ([networking.md](networking.md) §3), which keeps one field with one owner.

60 s is short, and that is the point: revocation becomes visible within a minute
([services.md](services.md) §4). It also means the window must cover the launcher's ticket request
through the first QUIC connect, which on Windows includes layer start, four mods loads and the image
map. That interval is unmeasured (open question 4), which is exactly why the handoff below can mint a
second ticket.

Redemption: the server keeps a `RedemptionCache` of seen `nonce` values, one ticket lifetime long.
At most `players x 2` live entries are possible inside 60 s; the cache is capped at 4096 and swept at
`2 x lifetime`, and an entry can be dropped early only because the ticket itself has expired. A second
presentation of a `nonce` is rejected and audited.

**Handoff into the game process.** The launcher writes the address and the ticket into the
single-use session file that [launcher.md](launcher.md) §9.2 already defines, with an owner-only
ACL; the client DLL reads it once. Nothing else crosses. If the ticket expires before the DLL
connects (a slow layer start), the DLL writes `ticket_expired` to the status file and waits; the
launcher mints a new ticket and rewrites the session file. That keeps the refresh token and the
session token in the launcher process — where the server's scripts cannot reach — and adds no new IPC
surface. This is the answer to the question launcher.md §9.2 leaves open; a session token in the game
process, or a long-lived token in the session file, is rejected because that process runs remote code.

**What a compromised game process yields.** The player's own spent ticket, and the ability to ask
the launcher for another as the player who is already sitting at the machine. It cannot act as
another player, and it cannot reach the account's services credential. That is the property worth
having.

### 7.3 Transport

QUIC means TLS 1.3 ([ADR-0016](decisions/0016-base-stack.md)): confidentiality and integrity are
given, and the *server* is authenticated by its certificate. There is **no client certificate** —
a client certificate would be exactly the reusable credential §7.1 removes; the client proves itself
with a ticket at the application layer instead.

This paragraph is the answer to [networking.md](networking.md) open question 8 ("how is the server's
TLS identity established"): self-signed, pinned, no CA and no certificate from the services. Self-hosted
servers cannot get a public CA certificate, a CA does not solve the problem anyway (any operator can buy
a certificate for a name nobody verified), and a certificate issued by the services would make the
services the trust root for every connection — the one role [ADR-0009](decisions/0009-server-licensing.md)
keeps out of the binary. The keypair is generated on the server machine and its private half never
leaves it ([services.md](services.md) §3.3). The model is **key pinning**:

- The server's QUIC certificate is self-signed with an Ed25519 key; its identity is the SHA-256
  fingerprint of the SubjectPublicKeyInfo, 32 bytes, shown in the server console and in
  `server.toml`.
- The master list entry for a listed server carries that fingerprint; the client checks the
  presented certificate against it through a `quinn` `ServerCertVerifier`.
- A direct connect to an address with no pinned fingerprint uses trust-on-first-use: the launcher
  shows the fingerprint, the user confirms once, it is stored per `(host, port)`. A *changed*
  fingerprint on a known server is a hard stop with both values shown — that is the case that
  matters.
- LAN: same mechanism, fingerprint copied from the server console or discovered by mDNS. No
  plaintext mode exists at all; there is nothing to configure down.

## 8. Malicious server

**Capabilities.** Chooses every resource it loads, therefore every client script and every UI page
that runs in the player's game process (D5: the server sends client scripts — this is the FiveM
model, and it cannot be removed without removing the model). Sees the player's IP and everything the
client sends. Can crash the client by sending malformed data, and can try to harvest credentials.

This is the honest part of the document: **a server can run code in your game process. The controls
are containment and consent, not prevention.**

| Attack | Control |
|---|---|
| Send client Lua that escapes the sandbox and owns the game process | same sandbox as the server side (R9, §8.1); the exposure is bounded by §7.2: nothing valuable is in that process |
| Send a UI page that reads files or phones home | per-resource origin, no `file://`, no node-style bindings, navigation blocked, CSP with `connect-src 'none'` ([ui.md](ui.md) §2) |
| Harvest a session token | there is none in the game process (§7.2) |
| Harvest the refresh token | never leaves the launcher |
| Replay the player's credential to another server | a ticket is bound to one server identity key and is single use (§7.2) |
| Lie about what a resource asks for | the launcher's server profile lists what the server's resources declare, from the signed manifests, not from anything the server says at runtime |
| Send malformed snapshots to crash or corrupt the client | `sixm-proto` decodes all bounds first; a decode error closes the session with a reason, never a panic (fuzz §8.1) |
| Freeze the client with a hung UI frame | the compositor never blocks on the UI ([ui.md](ui.md)); a stale frame is skipped |
| Fingerprint or track the player | accepted: the server sees the IP, and the client sends nothing else about the machine |

### 8.1 The Lua sandbox and host-function fuzzing (R9)

The sandbox itself is defined once in [ADR-0005](decisions/0005-scripting.md) and detailed in
[scripting.md](scripting.md): no `io`, `os`, `debug`, `package.loadlib` or `ffi`; text chunks only;
one state per resource; a memory limit; an instruction budget per tick. Security adds the
verification obligations:

1. **Absence, not denial, is preferred.** The client-side WIT surface contains no function that
   could read a secret, so there is no check to get wrong. Where a function must exist on both sides
   and behave differently (for example `files`), the server variant is a different generated
   function with a different capability.
2. **Every host function is fuzzed** (`fuzz_targets/host_function.rs`, §Tests): a real Lua state with
   the capability granted, arbitrary argument lists, checking for panics, for `mlua` errors that
   cross the FFI boundary unsafely, and for any write outside the package store root.
3. **The loader is fuzzed** with arbitrary text chunks, so a pathological chunk becomes a Lua error
   and not a process abort.
4. **The vendored Lua is pinned to a patch release and tracked.** A CVE in Lua is a SixM security
   release; the codegen and `sixm` CLI checks must not assume a specific patch.
5. **Host functions are written in Rust and `unsafe`-free** (`#![forbid(unsafe_code)]` on
   `sixm-scripting`), so the unsafe surface is `mlua`'s vendored C and Chromium's for CEF. Those two
   are the residual risk, stated as such.

## 9. Compromised central service

**Capabilities.** Can mint session tokens and tickets for any account, serve a forged master list,
deny service, and read what it stores. Cannot: sign a client update (the key is pinned in the
launcher binary and never on a service), sign a resource package (publisher keys never leave the
publisher), or read a server's world.

| Attack | Control |
|---|---|
| Forge a session token | possible — the services hold the signing key. Bounded by the 15-minute TTL and by refresh revocation |
| Forge a join ticket for any server | possible for the same reason. Bounded by the 60 s lifetime, single use, and the server's nonce cache ([services.md](services.md) §4) |
| Push a malicious client DLL | impossible: the update manifest is signed with a key pinned in the launcher, and an unknown `key_id` is a hard failure, not a fallback ([launcher.md](launcher.md) §7.1) |
| Push a malicious resource | impossible: resources are signed by publishers, and the operator's trust policy names the publisher keys it accepts (§10) |
| Serve a forged master list or a wrong server fingerprint | possible. Consequence: a player connects to the wrong server and sees a fingerprint warning on a known server. The mitigation is that the fingerprint check is the *only* thing the master list is believed about |
| Deny service | accepted. The design tolerates it: a running session needs no service (flow F in the implementation plan); dev-auth and LAN mode need none at all |
| Read account data | accepted for the data the service stores (email, hash, licence links). No plaintext passwords, no game data |

The structural answer is **key separation**: there are four kinds of key, and a compromise of one
does not imply another.

| Key | Signs | Held by | Trusted through |
|---|---|---|---|
| Session/ticket key | session tokens, join tickets | auth service | the public keys embedded in every release, selected by `kid` ([services.md](services.md) §3.3); works offline forever |
| Update key | launcher and client DLL manifests | SixM release process, offline | the launcher binary (`sixm-layers::manifest::TRUST_ANCHORS`, [launcher.md](launcher.md) §7.1) |
| Publisher key | resource packages | the publisher, offline | the server operator's trust policy; the client's per-server profile (§10) |
| Server key | the server's QUIC certificate and its join tickets bind to it | the server | the master list entry, or the launcher's pinned set (§7.3) |

Two identifier schemes, deliberately, because the two kinds of key live in different worlds:

- **Registered keys** (the services': session, ticket, licence) carry a `u16` `kid`, because a central
  authority enumerates them and two bytes are enough.
- **Self-certifying keys** (updates, resources, servers) carry an 8-byte `key_id` equal to the first
  bytes of SHA-256 of the public key, because there is no registry to look them up in: the id names
  the key by itself, so a trust decision can be stored as a bare string in a config file or a master
  list row.

Either way, rotation is additive: a verifier keeps a set, a new key is published one release (or one
`retires_after` date) before it is used, and no key is ever trusted because it appears in a message.

## 10. Resource signing

Ed25519, detached signature over the **exact bytes** of a generated manifest — the same rule as the
update manifest in [launcher.md](launcher.md) §7.1, deliberately: one rule, two artifacts, no
canonicalisation step and therefore no canonicalisation bug.

- `MANIFEST.toml` is generated by `sixm pack`, never edited by hand: schema version, resource name
  and version, publisher `key_id`, and one `[[file]]` entry per file with `path`, `size` and
  `sha256`.
- `MANIFEST.toml.sig` is the base64 detached signature over those exact bytes.
- The signature covers the file list, so it covers client scripts, server scripts, UI pages and data
  together. A publisher cannot sign a package and have a file swapped later.

What each party verifies, and when:

| Verifier | Verifies | On |
|---|---|---|
| Server operator, at install (`sixm res add`) | publisher `key_id` is in the trust policy; signature over the manifest; every file's `sha256` | every install and every update |
| Server, at resource start | the enabled digest in the trust policy matches the installed manifest digest | every start |
| Client, before running a package | signature over the manifest by a publisher key the server's signed trust policy names; then each file's `sha256` against the manifest | every join and every resource version change |

The client's trust input is the **operator policy**, signed with the server key whose fingerprint the
client already pinned (§7.3): "which publisher keys this server accepts, and which resources it has
enabled with which manifest digest." The client therefore verifies the operator's *statement* and
the publisher's *package*, and trusts neither alone. Whether v1 ships the signed policy or trusts the
TLS connection for the policy and only checks publisher signatures is open question 7.

Integrity on the wire is not enough on its own: TLS protects the bytes in flight, but a malicious
server is one who chooses what to send. The signature is what makes a package the *publisher's*.

## 11. CEF hardening

Owned by [ui.md](ui.md) §2; the security requirements it must satisfy are:

1. **One origin per resource**, `https://<resource>.sixm`, serving only that package's `files`
   through a scheme handler. Never `file://`, never `http`.
2. **No page gets a handle to the game, a native, or another origin.** The typed message bridge is
   the only channel, in both directions.
3. **Every other scheme aborted before the socket layer** (`http`, real `https`, `ftp`, `ws`), because
   the layer's sandbox filters the *title's* imports, not Chromium's.
4. **Navigation blocked** to anything but the resource's own origin; new windows and downloads
   refused; dev tools compiled out of release builds.
5. **CSP injected by the response**, not by the page: `default-src 'none'; script-src 'self';
   style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'`. There is no v1 path
   that widens `connect-src`: a page cannot reach any network at all, so a UI page can exfiltrate
   nothing even if the renderer is compromised. `'unsafe-inline'` for style only is a concession to
   inline stylesheets in the FiveM ecosystem; a resource that needs no inline style can tighten it.
   A later `ui.network` capability would have to name its origins in the manifest and be granted,
   and that is a new decision, not an extension of this one.
6. **Message bridge limits**: 64 KiB in both directions ([ui.md](ui.md)), schema-checked like any
   other declared message.
7. **Renderer sandbox**: open question 1. Chromium's sandbox may not survive inside a layer-run game
   on Windows (spike 8) and under Proton it may be off entirely (spike 12). If it is off, items 1-6
   are the whole isolation story, and that is an accepted risk stated as such, not a footnote.

## 12. Controls matrix

| Threat | Control | Crate | Milestone | Test |
|---|---|---|---|---|
| Undeclared or malformed event | declared id + schema decode before Lua | `sixm-security` (`event`), `sixm-proto` | M3, M6 | fuzz `event_payload`; integration: 1 000 malformed payloads, zero Lua calls |
| Oversized payload | `MAX_EVENT_PAYLOAD` (1 KiB, 32 fields), checked before allocation | `sixm-proto` (`limits`) | M3, M6 | unit at cap-1, cap, cap+1; fuzz |
| Event flood | per-event and per-client buckets, disconnect at 64 rate violations in 60 s | `sixm-security` (`rate`), `sixm-scripting` | M3, M6 | unit: bucket arithmetic; `sixm-bot` flood, tick stays inside budget |
| Teleport / speed | windowed delta bound, snap-back, counter | `sixm-sync` (`validate`) | M4 | recorded-session replay with injected teleports |
| Ownership claim | request + distance + lease + capability | `sixm-sync` (`ownership`) | M4 | integration: two bots claim one ped, one wins deterministically |
| Ticket replay | nonce redemption cache, 60 s lifetime | `sixm-security` (`ticket`, `redemption`) | M3 | unit + integration: second connect rejected, audited |
| Token replay against another server | ticket bound to the server's identity key, single use | `sixm-security` (`ticket`) | M3, M8 | unit: a ticket for server A is refused by server B |
| Forged token or ticket | Ed25519 over domain-separated bytes, key set by `key_id` | `sixm-security` (`signature`, `key`) | M3 | known-answer vectors; fuzz `token_decode`, `ticket_decode` |
| Impersonation via the game process | no reusable credential in the game process | `sixm-launcher`, `sixm-security` | M3, M5 | integration: the client process never holds the token; grep test on the crate's types |
| Capability escalation | `requested ∩ granted`, immutable `GrantSet` per state, check inside the generated host function | `sixm-security` (`capability`), `sixm-scripting` | M6 | codegen test: an unannotated WIT function fails the build; unit: a denied call returns `CapabilityDenied` |
| Sandbox escape via a host function | capability first, argument validation, fuzz | `sixm-scripting` | M6 | fuzz `host_function`, `lua_chunk` |
| Lua CPU or memory exhaustion | instruction budget, memory limit, stop on exhaust | `sixm-scripting` | M6 | integration: a while-true resource is suspended, the tick keeps its budget |
| Resource tampering in transit or at rest | Ed25519 manifest + per-file `sha256` | `sixm-resources` (`signature`, `package`) | M6 | fuzz `manifest_parse`; integration: one flipped byte refuses the package |
| Untrusted publisher | operator trust policy names the accepted publisher keys and enabled digests | `sixm-resources` (`trust`) | M6 | unit: unknown `key_id` fails closed; policy edit invalidates the digest |
| Malicious UI page | per-resource origin, blocked navigation, CSP, scheme allowlist | `sixm-ui-cef` (`origin`, `browser`) | M7 | integration: page attempts `fetch` to a remote host, request never leaves |
| Cross-resource UI read | one origin and one response context per package | `sixm-ui-cef` | M7 | integration: page A cannot read B's origin |
| Malicious client update | pinned update key, unknown `key_id` is fatal, anti-downgrade | `sixm-security` (`signature`), `sixm-launcher` | M5, M8 | unit: bad signature, unknown key, older version |
| Server identity | certificate fingerprint pin, hard stop on change | `sixm-net` (`identity`) | M3 | integration: self-signed server, wrong fingerprint rejected |
| Secrets reaching the client | absent client-side API, redacted types, no `Serialize` on credentials | `sixm-scripting`, `sixm-security` | M6 | unit: `Debug` output of every credential type contains `<redacted>`; integration: client snapshot has no secret field |
| Compromised master list | fingerprint is the only trusted datum; forged entry stops at the fingerprint mismatch | `sixm-launcher`, `sixm-net` | M8 | integration: forged list entry, warning shown |
| Fork removes the developer-mode cap (D9) | services refuse to list an unlicensed server and refuse to mint its tickets; `sixm-security::admission` is the in-binary cap | `sixm-services`, `sixm-security` (`admission`) | M3, M8 | integration: unlicensed server absent from the list, tickets refused; unit: the ninth player is rejected in developer mode |
| Log flooding as a denial of service | per-source rate-limited logging for security events | `sixm-security` (`audit`) | M3 | unit: 10 000 denials produce a bounded number of lines |

## 13. Accepted risks

| Risk | Why it stays | Compensating statement |
|---|---|---|
| A fork removes the 8-player cap (D9) | GPL, and any binary check is removable ([ADR-0009](decisions/0009-server-licensing.md)) | Real enforcement is service-side: unlisted and unvalidated. We document it and do not pretend otherwise |
| No anti-cheat ([ADR-0014](decisions/0014-later-scope.md)) | A layer-level cheat tool is indistinguishable from our injection; effort buys little | Server validation bounds what a modified client can *affect* (position, speed, state changes) even when it cannot be caught |
| A server can run code in the player's game process | It is the FiveM model (D5); removing it removes the platform | Containment (§8), no reusable credential in that process (§7.2), a visible server profile |
| The Chromium sandbox may be off (§11 item 7) | Depends on the layer and on Wine; open question 1 | Per-resource origin, blocked navigation, CSP, no filesystem scheme |
| The services can see who plays where | They issue tickets and list servers | Documented; offline and LAN modes do not need them |
| A resource publisher can ship a malicious update | Signing is identity, not safety | Operator trust policy plus client-side verification; a review step is the operator's |

## Implementation plan

### 1. Crates and modules

`sixm-security` (core, M3). `#![forbid(unsafe_code)]`. Depends on `sixm-common`, `sixm-proto`; used
by `sixm-resources`, `sixm-scripting`, `sixm-ui`, and both apps.

```
crates/core/security/
  Cargo.toml
  src/
    lib.rs          crate doc (Owns / Must not / Depends on / Entry points), `mod` lines, `pub use`
    error.rs        `Error` (thiserror) + `pub type Result<T>`
    config.rs       `Limits`: TTLs, rate defaults, cache sizes, with documented defaults
    key.rs          `KeyId`, `PublicKey`, `KeySet`, fingerprint, `key_id` derivation
    signature.rs    Ed25519 sign/verify over a byte slice; domain separation; key-set lookup
    token.rs        session token: encode, verify, `SessionClaims`
    ticket.rs       join ticket: encode, verify, `TicketClaims`
    admission.rs    `AdmissionPolicy`: licensed / developer / offline, the 8-player cap (D9)
    redemption.rs   `RedemptionCache`: seen ticket nonces, sweep, cap
    event.rs        `EventSchema`, `DeclaredEvents`, `validate`
    event/schema.rs field types, decoding, per-field bounds
    rate.rs         `RateLimiter` (token bucket), `BucketKey`, `RatePolicy`
    capability.rs   `Capability`, `GrantSet` (`grant`/`revoke`/`allows`), `effective`
    audit.rs        `AuditRecord` + the rate-limited emitter
  tests/
    token_vectors.rs      known-answer vectors for both formats
    ticket_replay.rs      second presentation of one ticket nonce
    admission.rs          licensed, developer and offline admission, the 8-player cap
    event_validation.rs   schema table, size bounds, nested-table depth
    rate_buckets.rs       arithmetic at the boundaries
  fuzz/
    Cargo.toml            its own workspace; nightly toolchain, CI job only
    fuzz_targets/token_decode.rs
    fuzz_targets/ticket_decode.rs
    fuzz_targets/event_payload.rs
```

`sixm-resources`, signing part (core, M6). The package, manifest and trust policy; the signature
*primitive* stays in `sixm-security` so the launcher and resources verify the same way.

```
crates/core/resources/
  src/
    lib.rs
    error.rs
    config.rs       store roots, size caps, trust policy path
    manifest.rs     `resource.toml`: scripts, files, ui page, capabilities, event schemas
    package.rs      `Package`, `Manifest`, load/unpack, the generated `MANIFEST.toml` view
    package/digest.rs  per-file `sha256` + `size`, path canonicalisation (reject `..`, links)
    signature.rs    verify a package against a publisher key (`sixm_security::signature`)
    trust.rs        operator policy: accepted `KeyId`s, enabled `(name, version, digest)`
    store.rs        on-disk store: fetch, verify, cache, evict, one root per package
    fetch.rs        download over `sixm-net` streams
  tests/
    manifest_signature.rs
    trust_policy.rs
    tampered_file.rs
  fuzz/
    fuzz_targets/manifest_parse.rs
```

Enforcement points elsewhere, named so this document's controls have an owner: `sixm-proto::limits`
(wire caps), `sixm-net::identity` (certificate fingerprint verification), `sixm-sync::validate`
(movement bounds) and `sixm-sync::ownership`, `sixm-scripting` (host functions, the sandbox, the
capability argument), `sixm-ui-cef::origin` and `browser` (origins, navigation, CSP),
`sixm-ui` (bridge schemas), `sixm-launcher` (session file, update verification), `sixm-services`
(key custody, argon2id, licence enforcement).

One junction needs saying because two documents name it: [networking.md](networking.md) puts
`try_admit(&Hello, peer)` in `sixm-net`, and [services.md](services.md) puts the decision in
`sixm-security::admission`. `sixm-net` sits below `sixm-security` in the crate order
(`00-context.md` §5.2) and must not call it, so `try_admit` takes a `&dyn AdmissionPolicy` supplied by
`sixm-server` and implemented by `sixm-security::admission`. The handshake owns the order of the
checks; security owns what each check decides.

### 2. Public interfaces

```rust
// sixm-security::key
pub struct KeyId([u8; 8]);
pub struct PublicKey([u8; 32]);
pub fn key_id(public: &[u8; 32]) -> KeyId;
pub struct KeySet { /* anchors, each with an optional retires_after */ }
impl KeySet { pub fn get(&self, id: KeyId) -> Option<&PublicKey>; }

// sixm-security::signature
pub fn verify_detached(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool;
pub fn sign_detached(key: &SigningKey, message: &[u8]) -> [u8; 64];
// No domain byte: artifact kinds are separated by disjoint key sets, which is the
// property a domain prefix would only imitate.

// sixm-security::token  (services.md §3.1 owns the layout)
pub const SESSION_TOKEN_LEN: usize = 115;
pub struct SessionClaims { pub kid: u16, pub issued: u64, pub expires: u64,
                           pub account: u128, pub session: u128 }
pub fn encode_session(claims: &SessionClaims, key: &SigningKey) -> [u8; SESSION_TOKEN_LEN];
pub fn verify_session(bytes: &[u8], keys: &KeySet, now: u64, skew: u64) -> Result<SessionClaims>;

// sixm-security::ticket
pub const JOIN_TICKET_LEN: usize = 163;
pub struct TicketClaims { pub kid: u16, pub issued: u64, pub expires: u64, pub nonce: u128,
                          pub account: u128, pub session: u128, pub server_key: [u8; 32] }
pub fn encode_ticket(claims: &TicketClaims, key: &SigningKey) -> [u8; JOIN_TICKET_LEN];
pub fn verify_ticket(bytes: &[u8], keys: &KeySet, own_key: &[u8; 32], now: u64, skew: u64,
                     seen: &mut RedemptionCache) -> Result<TicketClaims>;

// sixm-security::redemption
pub struct RedemptionCache { /* seen nonces, expiry, capped at 4096 */ }
impl RedemptionCache {
    pub fn new(capacity: usize) -> Self;
    pub fn check_and_insert(&mut self, nonce: u128, expires: u64, now: u64)
        -> Result<(), ReplayError>;
}

// sixm-security::admission  (services.md §3.2)
pub enum AdmissionMode { Licensed, Developer, Offline }
pub enum Admission<'a> { Admitted { account: u128, name: &'a str },
                         Rejected(Rejection) }
pub trait AdmissionPolicy {
    fn admit(&self, mode: AdmissionMode, ticket: Option<&TicketClaims>, dev_name: Option<&str>,
             players: usize) -> Admission<'_>;
}

// sixm-security::event   (`Payload` and `Scalar` are scripting.md §3's types, same crate)
pub struct EventSchema { /* name, direction, fields, max_payload, rate, burst */ }
pub fn validate(schema: &EventSchema, payload: &[u8]) -> Result<Payload, EventError>;

// sixm-security::rate
pub enum BucketKey { Event { resource: ResourceId, event: EventId, client: SessionId },
                     Client { session: SessionId }, Join { peer: SocketAddr } }
pub struct RateLimiter { /* token buckets, swept */ }
impl RateLimiter { pub fn take(&mut self, key: BucketKey, policy: &RatePolicy, now: Instant)
                       -> Result<(), RateError>; }

// sixm-security::capability  (scripting.md §3)
pub enum Capability { /* the fourteen in scripting.md §3, parsed from wit/capabilities.toml */ }
pub struct GrantSet { /* capability bits plus per-command grants */ }
impl GrantSet {
    pub fn effective(requested: &GrantSet, granted: &GrantSet) -> Result<Self>;
    pub fn grant(&mut self, capability: Capability);
    pub fn revoke(&mut self, capability: Capability);
    pub fn allows(&self, capability: Capability) -> bool;
    pub fn allows_command(&self, name: &str) -> bool;
}

// sixm-security::audit
pub fn record(record: AuditRecord);   // rate-limited per (kind, subject)

// sixm-resources::signature
pub fn verify_package(package: &Package, manifest_sig: &[u8; 64], publisher: &[u8; 32])
    -> Result<(), Error>;
// sixm-resources::trust
pub struct TrustPolicy { /* accepted KeyId -> PublicKey, enabled (name, version, digest) */ }
pub fn load(path: &Path) -> Result<TrustPolicy>;
pub fn permits(policy: &TrustPolicy, name: &str, digest: &[u8; 32], key: KeyId) -> bool;
```

### 3. Data

**Event schema**, declared in `resource.toml` (the rest of the manifest is
[scripting.md](scripting.md)'s; these fields are security's):

```toml
[[events]]
name = "bank:deposit"          # resource-prefixed, resolved to a declared id at join
direction = "client_to_server"
max_payload = 256              # bytes, <= the protocol cap; default 1024
rate = 5                       # per second per connection, default 15
burst = 5                      # default = rate
fields = { amount = "u32", account = "string" }   # strings are bounded by max_payload
```

**Signed resource manifest** (generated by `sixm pack`; signature in `MANIFEST.toml.sig`, base64,
detached over these exact bytes):

```toml
schema = 1
name = "bank"
version = "1.4.2"
key_id = "0d1f3a9c7b2e4418"

[[file]]
path = "client.lua"
size = 18432
sha256 = "9f2c…"

[[file]]
path = "ui/index.html"
size = 2170
sha256 = "41ab…"
```

**Operator trust policy**, `trust.toml` next to `server.cfg`:

```toml
[[publisher]]
key_id = "0d1f3a9c7b2e4418"
public_key = "base64:32 bytes"
name = "example team"

[[enabled]]
name = "bank"
version = "1.4.2"
key_id = "0d1f3a9c7b2e4418"   # the publisher this version must be signed by
digest = "sha256:…"           # the manifest digest; a changed digest is a changed resource
```

**Session token and join ticket**: the byte layouts in §7.1 and §7.2 — **115** and **163** bytes,
fixed width, from [services.md](services.md) §3.1. The fixed size is deliberate: parsing is
allocation-free, a wrong length is refused before any field is read, and the length carries no
information. A server holds one `KeySet`, one `RedemptionCache` (4096 entries, swept at
`2 x lifetime`) and its own identity keypair.

**Audit record** (log-only, never on the wire): kind, subject (`PlayerId` or peer address), resource,
detail, count. Rate-limited per `(kind, subject)` to one line per 5 s with a suppressed count, so a
flood cannot become a log flood.

### 4. Flows

**A. Join a listed server.**

1. Launcher: account logged in, access token fresh (refresh at 10 min, TTL 15 min). Refresh rejected
   -> the user is asked to log in again; the game is not started.
2. Launcher asks the services for a join ticket bound to that server's identity key. The services
   issue a ticket only for a listed, licensed server; a developer-mode server is joined in dev auth
   mode instead, with no ticket (D9).
3. Launcher installs or verifies the client DLL against the update manifest (signature with a pinned
   key, `sha256`, version not older than the installed one), then writes the session file with the
   address and the ticket.
4. Game starts, layer loads the DLL, the DLL reads the session file once.
5. QUIC handshake: TLS 1.3 with the server certificate; the fingerprint must match the pinned value
   for that server. **Mismatch -> abort** with both fingerprints in the launcher; the player is not
   connected and nothing is sent.
6. Application handshake, in this order: `Hello`'s protocol version (**mismatch -> reject**, reason
   shown by the launcher, no state allocated), ticket verify (signature under an embedded `kid`,
   `server_key` == our identity key, expiry within the 60 s skew, nonce unseen), then admission
   (`sixm-security::admission`: licensed, developer or offline, with the 8-player cap in the last two).
7. **Ticket expired** -> the DLL writes `ticket_expired` to the status file and retries once after
   the launcher rewrites the session file. **Nonce seen** -> rejected and audited, no retry.
8. Admitted: `PlayerId` from the ticket, display name, resources with their signed manifests.

**B. Event rejected by its schema.** Client script calls `TriggerServerEvent`. The client validates
against the same schema and fails the call with `resource:file:line` (no packet). If a modified
client sends it anyway, the server decodes the envelope, resolves the declared id, takes the rate
bucket, decodes the payload: **invalid -> dropped before any Lua call**, one audit record, one
profiler counter. An honest client and a hostile one are indistinguishable to the resource, which is
the point: the resource never sees a malformed payload.

**C. Rate limit hit.** Bucket empty -> the event is dropped, counted, and (for the aggregate bucket
only) audited once per 5 s. The tick does not slow down: dropping is O(1). A client that exceeds the
aggregate bucket continuously is warned, then disconnected after 30 s of continuous excess —
initial, tune in M9.

**D. Resource signature mismatch.** Server start: the installed digest is not the enabled digest, or
the signature does not verify against a trusted publisher -> **the resource does not start**, with
`resource.toml:1` and the reason; the server keeps running. Client, at join: a downloaded package
fails a file hash -> the package is deleted from the cache, the resource is not started on that
client, the launcher's server profile shows which resource and why. Neither side ever runs part of a
package.

**E. Capability denied.** Lua calls a host function without the effective capability -> the function
returns `Err` to Lua (never `nil`, never a panic), the call is audited with resource and function
name, the profiler counts it. Denials are throttled in the log, never suppressed silently, because a
resource that keeps asking for what it did not declare is either broken or probing. Three *distinct*
denied capabilities inside the first second of a resource's life means its manifest does not describe
its code: it is stopped, which is the fail-closed version of "the declaration is the contract".

**F. Token expired mid-session.** Nothing happens to the game session: it was admitted by a ticket and
the server needs no service to keep it running. The launcher refreshes in the background; a failed
refresh only stops new joins, the server list and the server profile. A running session outliving
the services is a design property, not an accident.

**G. Teleport rejected.** A client reports a position beyond the window bound -> the server keeps its
last accepted state, snap-backs the entity on the next snapshot, counts the rejection. 20 in 60 s ->
disconnect with reason `validation`, audited. The owner is not changed by a rejection, which keeps the
common case (a hitch) cheap.

### 5. Work order

Each step is one or two issues of size S or M. Mapped to the milestones in
[milestones.md](milestones.md).

| # | Step | Milestone | Size | Done when |
|---|---|---|---|---|
| 1 | `sixm-security` skeleton: crate doc, `error.rs`, `config.rs` with documented `Limits`, `audit.rs` | M3 | S | crate builds, defaults are in one file, `cargo xtask layering` passes |
| 2 | `key.rs` + `signature.rs`: Ed25519 verify and sign, `kid` and `key_id`, `KeySet`, no domain byte | M3 | S | known-answer vectors; an unknown `kid` and an unknown `key_id` both fail closed |
| 3 | `token.rs` + `ticket.rs`: the 115-byte session token and the 163-byte join ticket, encode and verify | M3 | M | known-answer vectors for both; wrong length and unknown `kid` refused; fuzz targets 1 and 2 in CI |
| 4 | `redemption.rs`: nonce cache, lifetime sweep, cap, eviction order | M3 | S | replay rejected; sweep does not leak; bounded memory under 10 000 inserts |
| 5 | `event.rs` + `event/schema.rs`: schema model, decoding, per-field bounds | M3 | M | table-driven tests; depth and size limits; fuzz target 3 |
| 6 | `rate.rs`: token buckets, three key kinds, sweep | M3 | S | boundary arithmetic; 1 M takes in one second stays O(1) each |
| 7 | `admission.rs`: the three modes and the 8-player cap, exposed as the `AdmissionPolicy` that `sixm-net::try_admit` calls | M3 | S | unit: licensed, developer and offline; the ninth player is rejected |
| 8 | Wire the gates into the handshake and the event path: `Hello` version, ticket, buckets, the two violation thresholds; developer mode without services | M3 | M | `sixm-bot` joins a dev server with no services; ticket mode rejects a replayed nonce and a ticket for another server |
| 9 | `sixm-net::identity`: certificate fingerprint verification for `quinn`, pinned set, TOFU record | M3 | M | self-signed test server; wrong fingerprint rejected; changed fingerprint is a hard stop |
| 10 | `sixm-sync::validate`: window bounds, caps from build data, counters, snap-back | M4 | M | recorded replay with injected teleports; zero false positives on the D1 trace |
| 11 | `sixm-sync::ownership`: request, distance, lease, capability, deterministic hand-over | M4 | S | two bots claim one ped; exactly one wins |
| 12 | `capability.rs` + the generated `Capability` enum; codegen fails on an unannotated WIT function | M6 | M | codegen test in CI; `effective()` fails closed both ways |
| 13 | `sixm-resources::manifest` + `package/digest`: parse, canonical paths, file hashing | M6 | M | fuzz target 4; `..`, absolute paths and links rejected |
| 14 | `sixm-resources::signature` + `trust`: package verification, operator policy, enabled digests | M6 | M | tampered file, unknown `key_id`, edited policy all fail closed |
| 15 | Host-function capability argument in the generated glue, and the audit hook | M6 | M | one denied call per capability in an integration test; no unguarded `pub fn` remains |
| 16 | Sandbox verification obligations (§8.1): fuzz targets 5 and 6, patch-release tracking note in `sixm-scripting` | M6 | M | fuzz corpus runs 100 k executions clean in CI |
| 17 | CEF origin, navigation and CSP enforcement, scheme allowlist, remote-origin capability | M7 | M | integration: a page cannot reach a remote host, another origin, or a file |
| 18 | Auth service: argon2id parameters, token minting, refresh rotation with reuse detection, `kid` rotation with overlap | M8 | M | unit + integration; a retired `kid` stops verifying once the overlap ends |
| 19 | Ticket key distribution and licence enforcement at the master list | M8 | M | unlicensed server absent from the list and its tickets refused |
| 20 | Update-manifest verification in the launcher against the pinned anchors (with `sixm-security::signature`) | M8 | S | bad signature, unknown key, downgrade all refuse and keep the old DLL |

Steps 1-9 are the M3 security core and are the only ones that can block the network core; 10-11 ride
on M4's sync work; 12-16 are M6 with [scripting.md](scripting.md)'s own order; 17 depends on spike 8's
result; 18-20 are M8 and unblock nothing before it.

### 6. Tests

| Kind | Where | What |
|---|---|---|
| Unit | `crates/core/security/src/**` `mod tests` | bucket arithmetic, token and ticket round-trip, wrong length, unknown `kid`, `effective()` both ways, cache sweep, the 8-player cap |
| Unit | `crates/core/resources/src/**` | manifest parse, path canonicalisation, digest comparison |
| Integration | `crates/core/security/tests/`, `crates/core/resources/tests/` | replay, tampered package, unknown key, edited policy |
| Integration | loopback QUIC with a test server | handshake order, protocol mismatch, ticket rejection, fingerprint mismatch |
| `sixm-bot` | `apps/bot` scenarios | flood an event name, flood the aggregate, send malformed payloads, claim an entity it does not own, teleport, reconnect with a spent ticket |
| Fuzz | `cargo-fuzz`, one crate per surface, nightly CI job | 1 `token_decode`, 2 `ticket_decode`, 3 `event_payload`, 4 `manifest_parse` (M6), 5 `lua_chunk` and 6 `host_function` (M6), 7 `ui_bridge` (M7) |
| In-game | `sixm-client` in the layer | the client process holds no credential; a resource with a remote-origin UI page works only when the capability is granted |

Fuzz targets 1-3 land with step 3/5 (M3), 4-6 with M6 (step 15), 7 with M7. Each target runs a
5-minute budget per PR and a longer nightly run; the `fuzz` crates are separate workspaces because
cargo-fuzz needs nightly and the project toolchain is pinned stable.

### 7. Spike dependencies

| Spike | Question this document depends on | If the answer is not the expected one |
|---|---|---|
| M1 spike 8 (CEF in the game) | Does Chromium's renderer sandbox survive inside a layer-run game, and does OSR give one renderer per origin? | If the sandbox is off, §11 item 7 becomes an accepted risk with items 1-6 as the whole isolation story; if one renderer per origin does not hold, the per-resource origin claim weakens and [ui.md](ui.md) open question 4 decides between per-resource browsers and frames |
| M1 spike 12 (Proton) | The same question on Linux, plus where a refresh token can be stored without DPAPI | If the sandbox cannot run under Wine, Linux UI is off in v1 ([answers-A](../bootstrap/answers-A.md) Q6) and open question 5 must be answered by a file with `0600` |
| M1 spike 6 (QUIC under larp) | Whether the client DLL reaches the server directly | If traffic must go through a launcher relay, the TLS peer becomes the relay: server fingerprint verification moves to an application-layer check, and §7.3's model changes (marked here, decided in [networking.md](networking.md)) |
| M1 spike 10 (mlua in the DLL) | The cost of the instruction-count hook | If the hook is too expensive per instruction, the CPU budget must be counted every N instructions, which changes the granularity of the stop policy (§6) |
| M1 spike 11 (VIctory loader) | Nothing in v1; VIctory is M10 | No change |

## Open questions

1. **Renderer sandbox under the layer.** Can Chromium's sandbox stay enabled for CEF renderer
   processes inside a layer-run game (M1 spike 8) and under Proton (spike 12)? This is
   [ui.md](ui.md) open question 8 handed to this document, so the two must be answered together. If
   the sandbox is off, are the per-resource origin, the blocked navigation, the scheme allowlist and
   the CSP enough for v1 as a stated accepted risk? Needs an answer before M7 starts.
2. Server identity for an unlisted server: resolved. Listed servers use the master-list fingerprint; an unlisted server (developer mode, LAN) uses trust on first use, with the fingerprint shown in the launcher and a hard error if it later changes. No mDNS in v1.
3. **Ticket handoff mechanics.** §7.2 puts the ticket in the launcher's single-use session file and
   refreshes it through the status file. With a 60 s ticket lifetime that round trip is on the
   critical path of every slow join, so: is it fast enough, or is a local broker (a named pipe in the
   launcher) worth the extra local surface? M5 measurement, [launcher.md](launcher.md) §9.2.
4. **How long a layer start actually takes**, from the launcher's Play to the first QUIC connect —
   the interval the 60 s ticket lifetime must cover, and the one number that decides open question 3.
   Unmeasured. M5.
5. **Refresh-token storage on Linux.** Secret Service through a new dependency, or a `0600` file under
   the config dir. Windows uses DPAPI. M5.
6. **Event schema versioning.** A client and a server can run different versions of the same resource,
   so two schemas for one event name can be live at once. Is a version field in the envelope enough,
   or must the handshake exchange a schema digest per resource and refuse a mismatch? M6.
7. **Does v1 ship the signed operator trust policy to clients** (§10), or does the client trust the
   server over TLS for *which* resources are enabled and verify only publisher signatures? The first
   is stronger and adds a distribution problem the master list may not solve in v1. M6.
8. **Vehicle speed cap.** 90 m/s is an assumption. Measure the fastest vehicle on 1.0.2.1 in M2, and
   check on the D1 trace whether legitimate vehicles exceed the one-second window cap during a network
   hitch (M4). Until then the rejection policy is deliberately non-punitive.
9. **Is the `debug` library compiled out of the vendored Lua** or only unregistered in the state
   (M6, spike 10)? An unregistered-but-present library is one `require` away from any future code
   path that registers the standard libraries differently.
10. Unsigned packages: resolved. Allowed only on a developer-mode server, which logs a warning per resource and tells each client in the handshake; clients show a "developer server" banner. A licensed server refuses unsigned resources.
11. **Does one event validation cost 5 µs** as [scripting.md](scripting.md) §10.1 assumes? If a
    schema decode plus a bucket check is more expensive, the 64/s per-client cap has to drop before
    M9 rather than at M9, because the cap exists to bound the tick, not to be tuned by it. M6
    benchmark, re-measured in M9.
