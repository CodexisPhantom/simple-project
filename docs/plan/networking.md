# Networking

Own netcode on top of game natives: QUIC through `quinn`, quantized bit-packed snapshots and deltas,
server-assigned ownership, per-client interest management
([ADR-0006](decisions/0006-netcode-authority.md), [ADR-0016](decisions/0016-base-stack.md)).
This document owns the wire: transport, message classes, tick and snapshot rates, quantization,
ownership and interest rules, the bandwidth arithmetic, and the compatibility policy.

Terms follow `docs/bootstrap/00-context.md` §6: *owner*, *snapshot*, *delta*, *interest management*,
*developer mode*, *build data*.

## 1. Invariants

1. The server is the only authority: it assigns ownership, validates every owner update and may take
   ownership back (D6). No client value is accepted without a check.
2. The client simulates only what it owns; everything else is a display value (D6, R4).
3. Bandwidth per client is a requirement like any other D15 budget, and it is O(N), not O(players),
   once players exceed N.
4. Nothing is guessed: an unknown protocol version, build or bitcode version is a rejection, never a
   fallback (D12, [ADR-0022](decisions/0022-build-identity.md)).
5. Every number below is derived in place, or marked "initial, tune in Mx".
6. v1 has no combat synchronization: health is cosmetic and damage from other players is disabled
   client-side ([ADR-0030](decisions/0030-no-combat-sync-v1.md)). Full combat sync is Later.

## 2. Transport

One QUIC connection per client, `quinn`, ALPN `sixm/0.3` (D16,
[ADR-0016](decisions/0016-base-stack.md)). Everything sits behind `sixm-net`'s `Transport` trait so a
different transport can replace it. The M9 measurement says it need not:

**Decision, 2026-12-24: `quinn` stays.** Measured at 1 024 players on an Apple M3 ([scaling.md](scaling.md)), against
the limits that M9-010 proposed before there were numbers:

| Question | Limit for a replacement | Measured |
|---|---|---|
| Share of the simulation tick (B5) | more than 10 % | none: the tick puts datagrams into a queue, and a thread of the network calls `quinn` |
| Its cost for a client | more than 25 % of decoding | not measured that way. Handing over a datagram takes 87 ns, and a bot, with its game side and all system calls, takes 2.4 ms of CPU a second |
| A fault that only a replacement cures | any | none; spike 6 reached the server directly (§2.3) |

- The threads of the network take 0.8 of a core at 1 024 players. System calls for UDP are 49 % of that, `quinn` 24 %,
  waking and scheduling 13 %, our own code 11 %, encryption 4 %. Any transport over UDP pays for the system calls, and
  one with encryption for that too, so a replacement can win at most a quarter of a core.
- QUIC adds 32 bytes to a datagram. 20 to 24 of them any encrypted transport needs as well, for its tag, a counter and
  the connection.
- The split is one CPU profile of 8 s. Allocations of the network threads were not counted, nor was anything measured on
  Linux or Windows, where sending many datagrams with one call would make the largest part smaller.

### 2.1 What goes where

| Class | Transport | Rate | Why |
|---|---|---|---|
| Snapshot (server to client, remote entities) | unreliable QUIC datagram | 20 Hz per client | Stale beats delayed: a lost snapshot is replaced 50 ms later, a retransmitted one arrives useless |
| Echo (server to client, authoritative state of the client's own entities plus acks) | unreliable datagram | 30 Hz | Same, and it carries the ack and tick reference the upload path needs |
| State update (client to server, owner upload) | unreliable datagram | 30 Hz | A position is valid for one tick; reliable delivery would queue stale states |
| Ack | piggybacked on the state update | 30 Hz | Free |
| Handshake (`Hello`, `Welcome`, `Reject`) | reliable bidirectional stream 0 | once | Must not be lost; the only place a version can be reported readably |
| Control (`PlayerJoined`, `PlayerLeft`, `EntitySpawned`, `EntityExit`, `SeatRequest`, `SeatRelease`, `SeatGranted`, `SeatDenied`, `OwnershipRevoked`, `TimeSync`, `Environment`, `SpawnFailed`, `EntityCreateRequest`, `EntityCreateDenied`, `ResourceAdvertisement`, `ResourceWantList`, `ResourceTransferFailed`, `ResourceStarted`, `ResourceStopped`, `NetEvent`, `StateBag`, `Convar`) | reliable stream, length-prefixed `bitcode` | event driven | Rare, small, must arrive exactly once. Direction allowlist: §7.8 |
| Resource files (§4.2) | reliable stream, one per file, ≤ 4 concurrent | join only | Client packages transfer at join ([ADR-0032](decisions/0032-resource-transfer-and-client-cache.md)); banks of bytes with a header, never executed from the stream |
| Scripting net events (`NetEvent`) | the same reliable stream | ≤ 64/s per client and direction | They must arrive once and in order ([scripting.md](scripting.md) §10.1). The ids they name come with `ResourceStarted` |
| State bags (`StateBag`) | the same reliable stream | on change, each key at most once per tick; from a client within the 64/s of its net events | The last value counts, and it must arrive ([scripting.md](scripting.md) §10.4) |

Two channels, not more: snapshot and echo share the datagram path and header, control messages share
one stream. A third priority class is added only when a measurement asks for it.

The connections of a server run on `[net] threads` threads (2), and its socket asks for buffers of
7.5 MB; the server warns when the system gives less.

### 2.4 Transport abuse limits

The client is never trusted ([ADR-0007](decisions/0007-security.md)); everything a peer sends before
and after admission is attacker-controlled. These limits sit in `sixm-net`/`sixm-sync` and fail closed.
All values are *initial, tune in M3/M9* unless derived here.

- **Handshake amplification.** The `quinn` server enables QUIC address validation (Retry). Until an
  address is validated the server sends at most the QUIC anti-amplification budget (3x the bytes
  received from that address, RFC 9000 §8.1) and allocates no session, world or queue state. Volumetric
  flooding at line rate stays a hosting-level problem ([security.md](security.md) §1); this bounds what
  the application adds to it: a spoofed `Initial` costs one Retry, not a session.
- **Half-open connection cap.** Connections that have not yet sent a valid admitted `Hello` each hold
  one fixed stub (the capped `Hello` read buffer plus the stub record; the `Hello` itself is ≤ 0.5 KiB,
  §3) and what QUIC keeps for them: at most 64 KiB of stream data on the one stream a client may open,
  and 16 KiB of datagrams. At most `2 x capacity + 16` half-open stubs may exist (derived: two full rounds of
  legitimate handshakes in flight, plus slack for churn; 80 at 32 players, 272 at 128).
  At most 8 half-open stubs per source IP (initial; `[net] max_half_open_per_ip`). Excess connections
  are refused at accept time, before any read. A stub expires after the handshake timeout below.
- **Handshake timeout.** 5 s from QUIC connect to a complete `Hello` (initial): a legitimate client
  sends `Hello` immediately after connect, and 5 s covers a loaded game process without letting a
  slow-loris peer pin a stub. Timeout closes the connection; it counts against the per-IP bucket.
- **Per-IP connection rate.** At most 10 new connections per minute per source IP (initial: a player
  behind NAT reconnecting a few times; a scanner does not get 600 attempts a minute of stub churn). The
  operator sets it with `[net] connections_per_minute_per_ip`, for a school, a LAN party or a load test
  behind one address. The bucket holds one minute of connections and refills over a minute. Excess is
  refused at accept time. Behind the §2.3 launcher relay the peer is the relay; the bucket then keys on
  the relay connection and the cap is per relay instead (same number, different subject).
- **Datagram flood.** Per admitted connection, a token bucket of 150 datagrams/s sustained, burst 300
  (derived: the legitimate rate is one `StateUpdate` per tick, 30 Hz, plus retransmitted control
  traffic on the datagram path is zero by design, so 5x headroom absorbs jitter and client bursts
  without admitting a flood; *initial, tune in M3*). Each datagram is also capped at
  `MAX_DATAGRAM_PAYLOAD` (§2.2) before decode. Excess datagrams are dropped and counted, never queued:
  the receive queue is bounded (1 024 datagrams per connection, *initial*), and when full the oldest
  queued `StateUpdate` is dropped, because a stale state update is worthless anyway (§2.1). Each second
  with an excess is one violation and feeds the disconnect counter of §7.3, so a flood ends after 20 s.
- **Control-stream flood.** Every control frame is length-capped at 4 KiB before decode (the largest
  legitimate frame is a `Welcome`; names inside frames are capped at 64 bytes, §2.1 in
  `sixm-proto::limits`). Per-connection control rate buckets: `SeatRequest`/`SeatRelease` 4/s each,
  burst 8; `SpawnFailed` and `EntityCreateRequest` together 1/s, burst 2. A frame over its bucket is
  dropped and counted without a reply (a reply is an oracle, [security.md](security.md) §5.1); repeated
  excess feeds the same validation disconnect counter (§7.3).
- **Per-connection memory after admission** is bounded by construction, not by trust:
  baseline ring ≈ 61 KB plus 2.3 KB of encoder scratch (§3 Data), the bounded queues above (the
  datagram inbox gives back what a burst took), the handle table (§5.3), and what QUIC
  keeps. Nothing a client sends can grow any of these: there is no client-sent length that allocates.
  The handle table grows with what the server shows the client, up to 4 096 slots of 8 bytes. A
  decode that would exceed its fixed buffer is dropped whole.
- **What QUIC keeps for one connection of a server**: 32 KiB of datagrams not sent yet (a new one
  pushes the oldest out, so a client that stops answering holds no more), 16 KiB of datagrams and
  64 KiB of stream data not read yet, and 4 MiB of stream data on the way to the client. The last is
  what a package goes through: about 40 MB/s for one client with 100 ms of delay. A client keeps
  72 received datagrams of full size (≈ 83 KB) until it reads them.

Implementation: M3-003 (QUIC server limits), M3-004 (handshake timeout and caps), M3-005 (half-open
registry), M4-018 (datagram/control buckets and counters).

### 2.2 Datagram payload budget

The whole QUIC packet must fit the smallest path MTU we accept, 1280 bytes for IPv6 (RFC 8200 §5), so:

```
1280  minimum IPv6 MTU
 - 40  IPv6 header
 -  8  UDP header
= 1232  for the QUIC packet
 - 29  QUIC short header: 1 flags + 8 connection id + 4 packet number + 16 AEAD tag
 -  3  QUIC DATAGRAM frame type and length
= 1200  for our payload
```

`MAX_DATAGRAM_PAYLOAD = 1152` bytes (1200 minus 48 held back for a future extension), clamped at
runtime to `quinn`'s negotiated `max_datagram_size()`. `TARGET_DATAGRAM_PAYLOAD = 640` bytes (initial;
not varied in M9, a link with real loss decides): a snapshot for a full interest set is emitted as several datagrams sharing one header and
one baseline, so losing one datagram costs a fraction of the state instead of all of it. At the
128-player sizing of §10 a full snapshot is 938 B, i.e. two datagrams.

### 2.3 The DLL's own network (Q1)

`answers-A.md` Q1 is the design position: the DLL's `ws2_32` imports resolve to the system DLL because
larp rebinds only the *title's* import slots
(`third_party/larp/crates/larp-loader/src/windows.rs:238-250`; no detour on any networking DLL,
`crates/larp-loader/src/detour.rs:1-26`). M1 spike 6 confirms it (result below).

- Sockets bind an explicit `0.0.0.0:0` or `[::]:0` of the server address family, never a wildcard
  dual-stack bind (gotcha 10 in `docs/plan/research/third-party.md`).
- **Fallback, not needed after spike 6:** the client DLL would reach the server through a relay in the launcher process over
  loopback, behind the same `Transport` trait (`sixm-net/src/relay.rs` plus a launcher-side task). Cost
  is one extra hop of latency and two extra copies per datagram; nothing in `sixm-proto`, `sixm-sync`
  or `sixm-world` changes. ADR required before building it.

#### Spike 6 result

Measured on 2026-12-22 on Windows 11, build 1.0.2.1. The echo server was `sixm-bot --spike-listen` on a
second PC of the LAN, and the probe sent 60 s of datagrams at 30 Hz from `sixm-client.dll` in the
game process:

| Where the probe ran | Handshake | Sent | Received | Ratio | Win32 error |
|---|---|---|---|---|---|
| `sixm-bot` outside the game (control) | 10.9 ms | 1,800 | 1,800 | 1.000 | none |
| larp-amd | 1,235.2 ms | 1,800 | 1,800 | 1.000 | none |
| ReVictory (RDNA3) | 13.5 ms | 1,800 | 1,800 | 1.000 | none |
| vodka-rdna (extra layer) | 60.3 ms | 1,800 | 1,800 | 1.000 | none |
| larp | not measured | | | | |

The server counted the same 1,800 echoes for each run. The DLL therefore reaches a server directly and
the relay is not needed.

- **larp is not measured.** It stops within 3 s of its start on the test machine (AMD RX 7900 XTX) with
  a removed GPU device, also without our DLL, so the 60 s window cannot run. larp-amd and ReVictory ship
  the same `net.rs` as larp, so the same result is expected there.
- The probe starts while the game loads. One run per layer does not say why the larp-amd handshake took
  1.2 s. The handshake timeout is 5 s, so it leaves room for that.

To repeat it, build `sixm-bot` with `--features spike`, start `--spike-listen <lan-ip>:<port>` on a
second host, run `--spike-probe <lan-ip>:<port>` as the control, then start a layer with
`SIXM_SPIKE_NET=<lan-ip>:<port>` and read the `spike6` line of the client log.

## 3. Handshake and sessions

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server
    C->>S: QUIC connect, ALPN sixm/0.3
    Note over C,S: TLS 1.3 from quinn, server identity owned by security.md
    C->>S: stream 0 Hello, fixed-layout header, no bitcode
    alt protocol, bitcode and build match, capacity free
        S-->>C: stream 0 Welcome with rates and N
        S-->>C: full snapshot for the entities in range
    else protocol version mismatch
        S-->>C: stream 0 Reject PROTOCOL
        S-)C: CONNECTION_CLOSE 0x10
    else server full
        S-->>C: stream 0 Reject CAPACITY
        S-)C: CONNECTION_CLOSE 0x11
    else build or token rejected
        S-->>C: stream 0 Reject BUILD or AUTH
        S-)C: CONNECTION_CLOSE 0x12 or 0x13
    end
```

`Hello` is a fixed-layout little-endian header, **not** `bitcode`, so a version mismatch is decided by
a reader that cannot misparse:

| Field | Bits | Note |
|---|---|---|
| `magic` | 32 | `0x364D5849` ("SixM") |
| `protocol` | 16 | major in the high byte, minor in the low byte |
| `bitcode` | 16 | pinned `bitcode` major.minor the build was compiled with |
| `client_version` | 32 | `sixm-client` semver, for logs only |
| `game_build_timestamp` | 32 | PE timestamp from build data ([ADR-0022](decisions/0022-build-identity.md)) |
| `game_build_hash` | 64 | truncated image hash from build data |
| `dev_name_len` + `dev_name` | 8 + up to 256 | the name of a guest, not an identity. A client with a ticket sends both, and the account rule of the server decides which one counts |
| `ticket_len` + `ticket` | 16 + 163 × 8 | join ticket minted by the services for this server's key ([services.md](services.md)); absent for a guest. The session token never reaches a game server (D7) |
| total | ≤ 0.5 KiB | once per connection |

`Welcome` (bitcode): `session: u32`, `server_tick: u32`, `tick_hz: u16`, `snapshot_hz: u16`,
`n_ped: u16`, `n_vehicle: u16`, `interp_delay_ms: u16`, `datagram_cap: u16`, `routing_bucket: u16`.
The server states the rates and N, so retuning interest management (R4) or the interpolation delay is
a server-side change, not a client release.

`Reject` (bitcode): `code: u16` (`0x10` protocol, `0x11` capacity, `0x12` build, `0x13` auth,
`0x14` banned), `server_protocol: u16`, `server_bitcode: u16`, `limit: u16`, `message: String`.
A `Hello` that breaks the fixed layout is a `0x10`. The server closes with the same code once the peer
has acknowledged the `Reject`, or after 1 s. Two closes carry no `Reject`: `0x20` when no complete
`Hello` arrived in time, `0x21` when the source IP is over its connection rate (§2.4). An admitted
session ends with `0x22` after too many rejections (§7.3), with `0x24` and the words of a script that
kicks its player, and with `0x23` when the client does not read its control stream and 16 384
messages wait: a lost `EntitySpawned` would leave the two ends with different handles. So many,
because a join is told at once: a name of every player and a spawn of what is around.

`Hello` validation is fail-closed and allocation-free: the fixed-layout reader checks the magic and
every length field against the remaining bytes before reading a variable field, `ticket` is exactly
163 bytes when present ([security.md](security.md) §7.2), `dev_name` is at most 256 bytes of UTF-8,
and trailing bytes after the last field are a rejection. A `Hello` over 0.5 KiB is refused before the
full read is buffered (the §2.4 stub cap). No session, world entity or queue exists before admission
passes: a rejected or timed-out peer costs one stub until the §2.4 timeout, and nothing else.

**Who may join.** `SessionRegistry::try_admit` asks the policy of the server, `sixm_security::Gate`: the operator says
how many places there are and whether players need an account ([ADR-0041](decisions/0041-open-servers.md)). The places
are checked before any world entity is created, so a rejected client costs one handshake and nothing else. Where
accounts are not required, `dev_name` names a guest, which is how `sixm-bot`, LAN and offline dev connect.

**Rejoin.** A session is `Session { id, player, entities, token_hash, last_seen_tick }`; the world
keeps its state for 30 s after a disconnect (initial, tune in M4), so a rejoin inside that window
reattaches the player and returns its ped where it stood. A new connection always gets a new
`session_id` and a fresh `Hello`.

**The D1 "join visible within 2 s" budget.** Handshake ≤ 100 ms (one round trip at 100 ms RTT) + spawn
of the remote ped through the async create natives ≤ 1.5 s (R2, measured in M1 spike 5 and M2) + first
snapshot ≤ 50 ms. The 1.5 s share is the risky one: open question 3.

## 4. Tick and snapshot rates

| Rate | Value | Derivation |
|---|---|---|
| Server simulation tick | 30 Hz fixed, 33.333 ms | D15, [ADR-0015](decisions/0015-performance-budgets.md) |
| Owner upload | 30 Hz | One update per tick is the finest the server can consume |
| Echo | 30 Hz, minimum 12 B even when nothing changed | The upload path needs an ack and a tick reference every tick to stay in lockstep |
| Snapshot (remote entities) | 20 Hz, on ticks where `(tick + client) % 3 != 0` | 30 / 1.5 = 20; staggering by client spreads snapshot building across the three ticks, two thirds of them per client |
| Far entities in a snapshot | 10 Hz, in every second one (§8) | Far away, the chord error of 100 ms is too small to see |
| Control | event driven, `TimeSync` at 1 Hz | One round trip per second keeps the interpolation clock inside ±5 ms |
| Environment (`Environment` control message) | on change, at join, heartbeat every 30 s | §4.1: the in-game clock and weather are server state, changed rarely |

Why 20 Hz for remote entities and not 30: the observer interpolates (§9), so its position error is the
interpolation chord error, not the staleness error. At 20 Hz that chord error is 2 cm for a sprinting
ped and 6 cm for a vehicle (§5.5), far inside D1's 0.5 m and 2 m. 30 Hz would cut both by a third and
cost 50 % more bandwidth. Revisit in M4 if the D1 log comparison says otherwise.

The tick is an absolute `u32` counter from server start (wraps after 4.5 years at 30 Hz); `server_tick`
in `Welcome` anchors the client's clock.

### 4.1 Environment clock and weather

`TimeSync` above is protocol clock sync for interpolation. It is not the in-game time of day. The
in-game clock and weather are world state, and the server is their only authority: without this, every
client renders its own single-player time and weather.

- Message: `Environment { version: u32, minute_of_day: u16, weather: u16 }` on the control stream
  (reliable), sent to every client in the bucket at join (immediately after `Welcome`), when an
  operator or a server script changes either value, and as a heartbeat every 30 s (*initial, tune in
  M4*) so a lost change cannot strand a client for a session. `version` is a server-monotonic counter:
  a client applies only a strictly newer version, which makes a replayed or reordered message a no-op.
  Every message sent has a version of its own, heartbeats included: one that repeats the last version
  could not correct a clock. The count is shared by all buckets, for clients that change bucket.
- `minute_of_day` is 0..1439. `weather` is an opaque index into the build-data `[weather]` table
  (`sunny` is 0; [game-adapter.md §14.1](game-adapter.md#141-single-player-state-suppression-and-environment-application)); the wire carries no weather name and no native id.
- Between messages the client advances the clock locally at the server-configured rate
  (`[environment] clock_rate`, game-minutes per real second; default 1.0 *initial, tune in M4* — the
  rate is a server-operator fact, not a game fact, and is not asserted here). The 30 s heartbeat
  bounds the drift a wrong local rate can accumulate.
- Applying a change to the game goes through `sixm-game-api`, with the natives of the build data. A
  build without them makes the client store the values and log once per change. That nothing differs in
  the game is then a measured dead end, not a silent one.
- Cost: about a dozen bytes on the reliable stream at join, on change, and once per 30 s. Inside the
  200 B/s control allowance of §10.

Server config:

```toml
[environment]
minute_of_day = 600        # 10:00, example only
weather = 0                # index into build-data [weather]
clock_rate = 1.0           # game-minutes per real second, initial
```

### 4.2 Resource transfer at join

A client-side resource cannot start from the server's disk: at join the server transfers the
verified client package (client scripts, shared scripts, `files` — never `server_scripts`) and the
client promotes it only after every file verifies ([ADR-0032](decisions/0032-resource-transfer-and-client-cache.md);
field lists and caps are [scripting.md §4.6](scripting.md#46-sending-client-packages-to-the-client-at-join),
owned there; this section owns the wire classes in `sixm-proto`). The client is never trusted and
the server is never trusted with code execution on the client (ADR-0007): bytes land in staging,
hash-checked, and nothing partially verified runs.

Four message classes, all fail closed:

1. **`ResourceAdvertisement`** (server → client, control stream, after admission). One frame per
   started resource, paginated `part`/`parts` so no frame exceeds the 4 KiB control-frame cap of
   §2.4; the client assembles all parts of a digest before acting. Per resource: name, version,
   package digest, key-id and signature when signed (M6-026) with the operator's `statement` for
   that key (security.md §10), the effective client capability set for that resource, and the
   client file list only — every file's path, size and SHA-256. `server_scripts` entries are absent
   by construction: the list is built from the client side of the manifest only. `withheld` has the
   hash of the entry of each other file, so that the client computes the package digest itself. The
   pages of a package follow each other in order. A resource that starts later is advertised then.
2. **`ResourceWantList`** (client → server, control stream). After the cache check, the client
   sends, per advertised digest not cached-and-verified, the missing or changed files, each with
   `have` = bytes already staged under a matching staging header (0 for a fresh file). A package
   whose digest is cached-and-verified sends no want and transfers zero bytes.
3. **File stream** (server → client, one reliable stream per wanted file, at most 4 concurrent).
   A header frame first — digest, path, size, file SHA-256, and `offset` (the byte to start from:
   `have` on a resume, 0 otherwise) — followed by the file bytes in offset order. The server seeks
   to `offset`; a want whose `have` exceeds the advertised size, or whose path is not in the
   advertisement for that digest, is refused without opening a stream. A staging header whose
   digest or size no longer matches the advertisement discards the file and restarts it from zero.
4. **`ResourceTransferFailed`** (client → server, control stream). The client reports a failed
   package once: resource, digest, file when applicable, and the reason — completed-file hash
   mismatch (expected and actual digest), signature failure, over-cap advertisement (which cap),
   or truncated stream. `Invalid` is an advertisement or a manifest that breaks a rule, and
   `NotStored` a disk that did not take the package. The server logs it and starts neither the resource nor its dependents on
   that client; it never retries in a loop (the same digest would fail the same way). The same
   reason is shown to the user by the launcher (launcher.md §8); the server message is for the
   operator log, not the user surface.

Caps are client-enforced protocol constants ([ADR-0032](decisions/0032-resource-transfer-and-client-cache.md),
derived in scripting.md §4.6; stated here because the wire carries them): 32 MiB per file,
512 files per package, 64 MiB per package, 256 MiB advertised per server, at most 4 concurrent
package streams, 30 s no-progress timeout. All *initial, tune in M6*. Caps are checked on the
advertisement before any byte moves: an over-cap advertisement fails that package via class 4
with no stream opened. The server enforces the same caps as a backstop when building the
advertisement. Admission comes first: no advertisement is sent to a connection that has not
passed §3. A second advertisement of a digest the client has, or is fetching, is ignored.

## 5. Wire format and quantization

Hand-written, bit-packed, quantized (D16). No serde, no reflection, no allocation: encoders write into
a preallocated per-client scratch buffer.

### 5.1 Primitives

- `BitWriter`/`BitReader` write and read 1–32 bit unsigned values and two's-complement signed values,
  LSB-first within a byte (arbitrary, but fixed once).
- A signed position offset is quantized against a *codec* that fixes bits and range; angles are
  quantized over the full `2π` circle and wrap; velocities are symmetric codecs around zero.

### 5.2 Datagram headers

| Message | Header | Bits |
|---|---|---|
| `Snapshot` | kind 3, `tick` 32, `seq` 16, `baseline_seq` 16, `part` 7, `last` 1, `record_count` 12 | 87 → 88, 11 B |
| `StateUpdate` | kind 3, `tick` 32, `ack_snapshot_seq` 16, `ack_bits` 8, `input` 92, `record_count` 8 | 159 → 160, 20 B |
| `Echo` | kind 3, `tick` 32, `ack_snapshot_seq` 16, `ack_input_seq` 16, `record_count` 8 | 75 → 80, 10 B |
| kind values | 0 `StateUpdate`, 1 `Snapshot`, 2 `Echo`, 3 reserved | 3 |

`seq` and `baseline_seq` are 16-bit serial numbers compared with wrap-around: at 20 Hz a 65 536 window
is 54 minutes and the baseline ring only looks back 1.6 s, so 16 bits is sufficient by construction, not
by assumption. `input` is 2×10 bits movement axis at 1/512, 2×12 bits camera at 1/2048 turn, 16 bits
buttons, 32 bits client input tick: 92 bits. A full snapshot, which has no baseline, sends
`baseline_seq = seq`. `ack_bits` bit *i* acks `ack_snapshot_seq - i`, so zero acks nothing. Padding
bits are zero and a decoder refuses anything else.

A snapshot that needs several datagrams repeats `tick`, `seq` and `baseline_seq` in each, numbers them
from 0 in `part`, and sets `last` on the final one. A snapshot has at most 128 datagrams; records that
would need more are left out, as those over the budget are.

The records of an echo and of a state update have no baseline: every field is written. The entities a
client simulates are in its echo and never in its snapshots, which is how it learns what is its own.

### 5.3 Ped record

An entity is written only if at least one field differs from its acked baseline, so an idle ped costs
24 bits. The mask names the fields present.

| Field | Bits | Encoding | Precision |
|---|---|---|---|
| `handle` | 16 | 12-bit client-local index + 4-bit generation | 4 096 tracked entities per client |
| `mask` | 8 | bit 0 rel pos, 1 abs pos, 2 yaw, 3 movement, 4 speed, 5 health, 6 flags, 7 reserved | |
| `position` relative | 36 | 3 × 12-bit signed, step 16 m / 2048 = **7.8125 mm**, range ±16 m | 0.7 cm over 3 axes |
| `position` absolute | 69 | 3 × 23-bit signed, step **1 cm**, range ±41 943 m | 1.7 cm over 3 axes |
| `yaw` | 12 | `2π/4096` = 1.53 mrad = 0.088° | 0.044° |
| `movement` | 5 | enum: idle, walk, run, sprint, jump, fall, land, climb, swim, enter vehicle, in vehicle, dead, 20 free | |
| `speed` | 6 | 0–8 m/s, step 0.125 m/s | 0.06 m/s |
| `health` | 8 | 0–255, scaled by `sixm-gta6` | cosmetic only: no combat sync in v1 ([ADR-0030](decisions/0030-no-combat-sync-v1.md)); the server stores and forwards it and nothing gameplay-facing may consume it |
| `flags` | 4 | on foot, attached, frozen, dead | |

Typical moving ped record: 16 + 8 + 36 + 12 + 5 + 6 = **83 bits** (10.4 B); with an absolute position,
116 bits (14.5 B). The absolute form is used on spawn, after a legal teleport, when the offset would
exceed ±16 m, and on a rebase.

**Why these ranges hold.** A ped cannot exceed 8 m/s on foot (sprint, measured in M2), so one round
trip plus one snapshot interval is 8 m × 1.05 s = 8.4 m, inside ±16 m with a 1.9× margin. A ped in a
vehicle is not sent as a free body at all (§7.2): it is attached and costs a flags change.

### 5.4 Vehicle record

| Field | Bits | Encoding | Precision |
|---|---|---|---|
| `handle` | 16 | as above | |
| `mask` | 8 | bit 0 rel pos, 1 abs pos, 2 rotation, 3 velocity, 4 flags, 5 occupancy, 6 damage (no field yet, refused), 7 reserved | |
| `position` relative | 42 | 3 × 14-bit signed, step 256 m / 8192 = **31.25 mm**, range ±256 m | 2.8 cm over 3 axes |
| `position` absolute | 69 | as the ped, 1 cm | 1.7 cm |
| `rotation` | 30 | yaw, pitch, roll × 10 bits, `2π/1024` = 6.14 mrad = 0.352° | 0.18° per axis |
| `velocity` | 30 | 3 × 10-bit signed, step 0.25 m/s, range ±128 m/s (461 km/h) | 0.13 m/s |
| `flags` | 6 | engine on, braking, rolling, airborne, siren, damaged | |
| `occupancy` | 4–68 | 4-bit seat mask + one 16-bit handle per taken seat, only when it changes | |

No record carries its entity kind either: the receiver knows it from the handle. A handle it does not
know therefore ends the datagram, because the record's length cannot be derived.

No record in either table carries a model id. The model a client must spawn is carried exactly once by
`EntitySpawned` (§7.6) when the entity first enters the client's interest set; a snapshot record for an
entity the client has no spawn for is dropped and counted, never guessed at.

Typical moving vehicle record: 16 + 8 + 42 + 30 + 30 + 6 = **132 bits** (16.5 B). ±256 m covers
40 m/s × 1.05 s = 42 m with a 6× margin, and 120 m/s for 2 s.

### 5.5 Quantization against the D1 thresholds

The D1 threshold is a *display* error compared between the owner's log and the observer's log
([ADR-0001](decisions/0001-mvp-scope.md)). Three terms, for a sprinting ped (8 m/s, 1 m turn radius)
and a fast vehicle (40 m/s, 8 m turn radius), both at 20 Hz:

| Term | Ped | Vehicle |
|---|---|---|
| Quantization, 3 axes | √3 × 7.8125/2 = 6.8 mm | √3 × 31.25/2 = 27 mm |
| Orientation | none (yaw only rotates the model) | 0.18° at 4 m half length = 12.3 mm |
| Interpolation chord `R(1 − cos(vΔt/2R))` | 1 × (1 − cos 0.2) = 20 mm | 8 × (1 − cos 0.125) = 62 mm |
| **Sum** | **≈ 27 mm** | **≈ 102 mm** |
| D1 threshold | 500 mm | 2 000 mm |
| Margin | 18× | 20× |

The wire leaves ~95 % of the D1 budget to the game side (native set-position, animation, attachment),
which is where the uncertainty is: those terms are unquantifiable until M2. If M4 measurement shows the
game side eating the budget, the lever is the snapshot rate (30 Hz cuts the chord term by a third),
then one extra bit per ped axis (3.9 mm step).

## 6. Delta compression against acked baselines

Snapshot-delta history, Quake 3 and Source shaped, per client:

1. The server keeps a ring of the last **32** snapshots it sent to a client (`BaselineRing`), each
   holding the full state of the entities in it. 32 at 20 Hz is 1.6 s of history.
2. The client acks a sequence once it has applied **every datagram** of that snapshot (`part`, `last`),
   newest first, in the one-byte `ack_bits` window of its `StateUpdate` (the last 8 sequences as a
   bitmap). Parts that contradict each other, such as two marked `last`, never complete one.
3. A new snapshot names `baseline_seq`, the newest acked sequence still inside the ring that is an
   even number of snapshots back, or the newest acked one when there is none. Every record is encoded
   against **that** baseline, so no snapshot depends on another in-flight snapshot. The even number is
   for the entities that are in every second snapshot only (§8): such a baseline holds them.
4. A record is written in full (absolute position, all fields) when the entity is new to the client,
   absent from the baseline, or when its delta does not fit the remaining datagram space.
5. If no baseline is inside the ring (1.6 s without an ack), the server sends a full snapshot. That is
   the recovery path, not a special message.
6. `EntityExit` (reliable) removes an entity from the client and from the ring, so a stale handle can
   never be reused for a different entity.
7. Sequence replay check: `seq` is a 16-bit serial number. The client drops a snapshot whose `seq` is
   behind the newest applied `seq` under serial-number arithmetic (RFC 1982 style, window 2^15), and
   drops one whose `baseline_seq` it has already discarded as too old. A replayed datagram from inside
   the connection (a modified client re-sending captured bytes in a fresh QUIC packet) therefore
   changes nothing; the server-side twin of this check is the monotonic-tick row of §7.3.

A datagram that arrives is shown at once, whether the rest of its snapshot arrives or not; only the
ack waits. No repair packet and no retransmission timer for state.

The ack is for the whole snapshot because the server cannot know which records a lost datagram had. An
ack of a part names a baseline the client does not have: it cannot read such a record, so it does not
ack that datagram either, and the server goes on encoding against the same baseline. Measured with the
real encoder, ring and decoder, 64 peds and 16 vehicles at 20 Hz, 40 000 snapshots per case:

| | Ack of any part (protocol 0.1) | Ack of the whole snapshot | Every datagram acked alone, its records naming their baseline in 6 bits |
|---|---|---|---|
| 420 B payload, 1 % loss: entities out of date | 82 %, most datagrams unreadable | 1 % | 1 % |
| 640 B payload, 10 % loss: entities out of date | 17 %, one for 94 s | 10 % | 10 % |
| Bytes per snapshot, 1152 B payload | 588 | 589 | 648 |
| Memory per player, server / client | 61 / 61 KB | 61 / 64 KB | 267 / 123 KB |

The client keeps one snapshot more than the server, 33: the first datagram of a new one takes the place
of the oldest, which the server may still encode the others against.

The third way was rejected: it costs 10 % more bytes and four times the memory on the server, and
under the loss measured it shows nothing sooner. What the chosen way costs is that a snapshot of many
datagrams completes less often the more it has (0.9ⁿ at 10 % loss). When none completes for 1.6 s,
the ring holds no acked one and the server sends full records, which need no baseline.

## 7. Ownership model

[ADR-0006](decisions/0006-netcode-authority.md): the server decides, the owner simulates, the server
validates and can take back. This section states the rules; the implementation plan's flows give the
sequences.

### 7.1 State

```rust
pub enum Owner { Server, Client(ClientId) }        // 4 B packed
pub enum Ownership {                               // 8 B; the holder is the `owner` column
    Free,
    Held,
    Transferring { to: ClientId, tick: Tick },     // from the current `owner`
    Frozen { until: Tick, wronged: bool },
}
```

`Held(x)` in this document means `owner = x` with `ownership_state = Held`.

- A player's own ped is `Held(Client(that client))` for the life of the ped.
- A vehicle is `Held(Client(driver))` while driven, `Free` when nobody is in it, `Held(Server)` while
  parked and unowned. A server-owned entity goes through the same interest and snapshot path as any
  other entity (§8, §6): its record is omitted while unchanged against the baseline, sent in full on
  interest entry, and frozen between changes. There is no separate server-entity rate.
- Ownership is per entity, not per player: one client can own its ped and a vehicle at once.

### 7.2 Assignment and transfer, seats

Seats are a small closed set: `Driver`, `FrontRight`, `RearLeft`, `RearRight` (2-bit index; v1 uses the
first two, per D1). Seat offsets in vehicle space are **build data**
(`data/builds/<build-id>.toml`, `[seats]`), because they are a game fact, not a SixM fact (layering
rule 2).

- **Entering as driver.** `SeatRequest { vehicle, seat: Driver }` on the control stream. The server
  grants when the vehicle exists, the driver seat is free, the vehicle is `Free`/`Held(Server)`, or
  its owner has been silent for 15 ticks, and the requesting ped is within 3 m of a door (initial;
  measured in M2), and both are in the same routing bucket. The door distance is computed from the
  server's last accepted position of the requesting ped, never from a client-claimed position: a
  request that teleports the *claim* gains nothing. A request arriving while the vehicle is
  `Transferring` is denied with `Occupied` (deterministic; the client retries), never queued — one
  in-flight transfer per vehicle. Requests are rate-limited per §2.4, and repeated denied spam counts
  as validation violations (§7.3). The grant makes the requester owner of the vehicle and sends
  `OwnershipRevoked` to any previous owner.
- **Entering as passenger.** Same request with `seat: FrontRight`. The vehicle's owner does **not**
  change: the driver keeps simulating it. The passenger's ped becomes attached
  (`attached_to = vehicle`), and from then on the passenger client stops sending ped transforms and
  sends `movement` and `flags` only. The server derives the ped transform from the vehicle transform and
  the seat offset, and so does every observer, so a seat costs one occupancy record and no per-tick ped
  record.
  An update without baseline has every field, so the passenger repeats the transform the server sent
  last, and the server reads only the rest.
- **Leaving.** `SeatRelease { vehicle, seat }`: the passenger's ped becomes free and owned by its own
  client again; the driver's release makes the vehicle `Free` and the server parks it. The first
  update after it may be 3 m from the seat (initial): the ped gets out beside the vehicle, which no
  walking speed explains.
- **Changing seats** is leaving, then asking for the other seat. The client sends both at once.

### 7.3 Validation

Every `StateUpdate` record passes `Validator::receive` before it reaches the world:

| Check | Rule | Failure |
|---|---|---|
| Ownership | `owner(id) == Client(sender)` | drop the record, count a violation |
| Speed | `dist(Δpos) / Δt ≤ max_speed[kind][movement] × 1.25 + 0.5 m/s` | reject, count |
| Teleport | `dist(Δpos) ≤ max_speed × Δt + 2 m` | reject, count, take back on the 3rd in 30 ticks |
| State change | `movement` and `seat` transitions are legal (no `in vehicle` without an occupancy row, no `dead` to `sprint` in one tick) | reject, count |
| Monotonic tick | `tick > last_update_tick` and `tick ≥ server_tick − 15` | drop silently (stale or replayed) |
| Future tick | `tick ≤ server_tick + 30` (1 s of future allowance, initial) and the `input` tick inside the update is non-decreasing per session, compared with the newest update only: a datagram that others overtook is stale, not a violation | drop, count a violation |
| Field range | quantized values inside their codec range; movement and seat enums inside their defined values; a handle resolves to an entity in the sender's bucket | reject, count a violation |
| Health | any 8-bit value is in range by construction (the field cannot exceed 255 on the wire) | accepted and cosmetic only ([ADR-0030](decisions/0030-no-combat-sync-v1.md)); no gameplay effect, ever, in v1 |

Updates of a former owner are dropped without a count while they may still be in flight or show that
it agrees with the server again (§7.4). A ped that was `dead` may appear anywhere once, in the update
that ends it or in the 2 s after. `Δt` is at most 15 ticks, after which a silent owner has lost the
entity, unless the server itself stood still: then it is as long as that pause. The echo does not name
the input of an update that came too late: the client would take the state in it for a correction.

The client says `fall` for a ped faster than a sprint. A server that stood still for more than a second
goes on in the tick it should be in *before* it reads what arrived, or honest updates would count as
future ones. A disconnect is in the server's log with
how often each rule was broken, and the last refused move.

`max_speed` per kind and movement state comes from M2 measurements in `sixm-gta6` and lives in
`SyncConfig` (initial: ped walk 3.0 m/s, sprint 8.0 m/s, vehicle 60 m/s; tune in M2). Resolved
with [security.md](security.md) §5.2: there is one validation policy, the per-tick checks above
(ped sprint 8 m/s, vehicle 60 m/s initial), and no 1 s-window check (12/90 m/s) — security.md
§5.2 states the same caps and mechanism; M2 measurement and the M4-004 D1 trace tune the numbers,
they do not resurrect a second policy. The 1.25 factor and
the 2 m teleport allowance are slack for quantization, tick jitter and simulation order, not for
cheating: a speed hack has to exceed the limit every tick to be useful, so it is caught on the third
tick.

**Arriving far away.** A new player's ped appears at `[net] spawn_position` (default: a street by
ViceHook's first landmark), and a correction can move it anywhere. After a move of more than 50 m the
game may not have the ground there, so the client holds the ped (`FREEZE_ENTITY_POSITION`,
`REQUEST_COLLISION_AT_COORD`) until `HAS_COLLISION_LOADED_AROUND_ENTITY` has said yes for 2 s, 30 s at
most, and tells the server it is where it was put. Whatever else moves it meanwhile is undone, and
every end of a session lets it go. 50 m: ViceHook had the ground loaded when it waited 150 m above a
place and never from 800 m, and a correction for walking or running is a few metres. A vehicle that is
moved far is not held. None of this was tried in the game.

### 7.4 Take-back

A take-back sets `Ownership::Frozen { until: tick + 60, wronged: true }`, broadcasts the server's last
accepted state to the interest set, sends `OwnershipRevoked { entity, reason }` to the offender on the
control stream, and freezes the displayed state for 2 s (60 ticks). After the freeze the entity is
`Held(Server)`; ownership is offered back only if the offender's next three updates agree with the
frozen state within the teleport allowance. Reasons: `Speed`, `Teleport`, `StateChange`, `Silent` (no
update for 15 ticks, i.e. 500 ms), `Handover`, `Disconnect`.

`OwnershipRevoked` is reliable on purpose: an offender that never learns it no longer simulates would
keep sending conflicting state. Observers learn from the snapshot, which now carries server values.

### 7.5 Disconnect

The server keeps the session record for 30 s (initial, tune in M4), sets every entity it owned to
`Held(Server)` and frozen, and sends `EntityExit` for the ped so observers delete it. A vehicle the
departed client was driving stays in the world as a frozen object with occupancy cleared, claimable by
the next player. After 30 s the session record and the ped row are freed (generation bump); vehicles
are **not** despawned on this timer — a vehicle leaves the world only through §7.6 despawn.

### 7.6 Entity creation: server-authoritative spawn

Nothing above can run without a way for non-player entities to exist in the server world: the D1 test
needs two players sharing a car plus a parked car (§10.2), and §7.2 grants seats in vehicles that must
have been created by someone. The server is the only creator. `World::spawn` (§2 interfaces) is called
by the server simulation thread only, allocates the `EntityId`, and decides the owner (`Held(Server)`
for a created vehicle; a player ped is created at admission, §3). No client message ever allocates an
entity id.

**Creation sources, in v1 order of introduction:**

1. **Server config / scenario file**, at startup: a list of spawns the operator placed. This is what
   seeds the D1 vehicles. Example (positions are operator config values, not game facts):

   ```toml
   [[spawn]]
   kind = "vehicle"
   model = "sultan"          # a build-data [models] name, §7.6 allowlist
   position = [120.0, 44.0, 0.0]
   heading_deg = 90.0
   bucket = 0

   [[spawn]]
   kind = "vehicle"
   model = "brigade"
   position = [126.0, 44.0, 0.0]
   heading_deg = 90.0
   bucket = 0
   ```

2. **Server scripts** (M6): a server-side script asks the host to create an entity; the host sends the
   same internal request the config path uses, with the resource's capability checked first
   (the scripting-side rule is §7.7). The script receives the server `EntityId` only on success.
3. **Client request** (`EntityCreateRequest`): **default deny.** `allow_client_create = false` in
   `SyncConfig` for v1, so a client request gets `EntityCreateDenied { reason: Disabled }`. The
   message exists so a later operator opt-in does not change the wire; the server path below is
   written and tested with the flag off.

**Model allowlist.** A spawn names a model by its build-data `[models]` name in config (source 1) or
by 64-bit model id on the wire (sources 2–3, after the server resolves the name/id).
The allowlist is the intersection of (a) the model's presence in the game build data the server was
given (`[models]` in `data/builds/<build-id>.models.toml`, which the server carries: the vehicles and
people of the build and `player_ped`, what a player looks like to the others; a `build_data` file of the
operator adds to them) and (b) the operator's server config list when one is set.
A client-chosen model id outside build data is denied even when client creation is enabled: the
client can never make the server spawn a model the server's build data does not name. On the client
side the same rule protects the game process from a malicious server: `EntitySpawned` with a model id
absent from the client's build data is refused, logged, and reported as `SpawnFailed` (§4 flows);
the entity is excluded from that client's interest set for 10 s, exactly as a failed async spawn.

**Bounds (initial, tune in M4/M9; all fail closed, checked before `World::spawn` allocates):**

| Bound | Value | Derivation |
|---|---|---|
| World hard cap | 2 048 entities (§3 Data) | the SoA capacity; no bucket setting may exceed it |
| Vehicles per bucket | 256 | 128 players at capacity, two vehicles per player in the same bucket; M9 re-derives |
| Server peds per bucket (non-player) | 128 | one scripted ped per admitted player at 128 players; M9 re-derives |
| Client-created alive per client (when enabled) | 4 | a requesting player needs a car at hand, not a fleet |
| Client create rate (when enabled) | 1/s sustained, burst 2, per client | spawn is a rare operator-intent action; the bucket also caps `EntityCreateDenied` spam. The §2.4 bucket lets the burst through and drops what is over it; of what it lets through, a request within 1 s of a creation is `RateLimited` |
| Position | inside the absolute codec range (§5.3) and, when build data carries world bounds, inside them | an out-of-range spawn could never be encoded |
| Kind | `ped` or `vehicle` only | objects/props are Later ([ADR-0031](decisions/0031-server-authoritative-entity-creation.md)) |
| Bucket | config value (source 1), creator's bucket (source 3); never client-chosen across buckets | a client cannot spawn into a bucket it is not in (D17) |

A denied creation allocates nothing, replies to the requester only, and is counted
(`sixm_server_entity_create_denied_total{reason}`, named for observability in M4-016). Sources 1–2
past a cap fail at load/call time with the same counter and a log line; they never evict another
entity to make room.

**Telling clients.** Creation is announced on the control stream with
`EntitySpawned { entity: EntityId, kind: EntityKind, model: u64 }`, sent to a client when the entity
first enters that client's interest set (§8) and again if it re-enters after an `EntityExit`. It is
sent before the first snapshot record for that entity, so the client knows what to spawn before it
must move anything; the initial transform rides that first full snapshot record (§6 item 4). The
reliable stream gives exactly-once delivery per interest entry; a client that receives a snapshot
record with no preceding `EntitySpawned` drops the record (§5.4 note). The message does not carry the
wire handle: the client keeps a handle table (§5.3) of its own and repeats the changes in the order of
the stream (a handle per `EntitySpawned`, one freed per `EntityExit`), so both ends hold the same one. Interest exit and server
despawn both use `EntityExit` (§8); after it, a re-entry sends a fresh `EntitySpawned` and the handle
generation has moved on.

**Despawn.** Server-only: config reload/removal, an admin action via the server console, a server
script (M6), or `World` shutdown. `EntityExit` goes to every interested client and the row is freed
with a generation bump. Clients never despawn server entities except through interest exit during
their own session (which the server still owns).

### 7.7 Replication rule for script-spawned entities

Scripting exposes client `CreatePed`/`CreateVehicle` (local-only) and a distinct server-side
creation function returning `EntityId` (scripting.md §2.3 `server-entities`); the v1 WIT
`entity-kind` has no object arm. Whether anything replicates is a netcode rule, stated once here
and binding on the M6 scripting work
([ADR-0031](decisions/0031-server-authoritative-entity-creation.md)):

| Created by | Ped / vehicle | Object | Replicates? |
|---|---|---|---|
| Client script | local-only: a game-local entity, invisible to others, no `EntityId`, no wire record | local-only, and absent in v1 (below) | **No.** |
| Server script | server-created (§7.6 source 2): `Held(Server)`, `EntitySpawned` + snapshots | Later (below) | **Yes**, as a server-owned entity |
| Server config / operator | §7.6 source 1 | Later | **Yes** |

Consequences, all deliberate:

- A client script cannot promote a local entity into a replicated one. There is no adoption message.
  With `allow_client_create` on (never in v1 default), `EntityCreateRequest` creates a *new* server
  entity; the local one still exists only on that client and the script must delete it itself.
- A server-created ped is frozen at its spawn transform in v1: server scripts set position/heading at
  creation; moving a scripted ped over time needs a server update path that does not exist yet
  (open question 16, M6 design). Vehicles are the normal case: a driver claims one via §7.2 and the
  vehicle then simulates on that client.
- `DeleteEntity` from a client script deletes only the local entity. Deleting a replicated entity is
  a server action (§7.6 despawn) — from a server script (M6) or the console.
- **Objects/props: Later.** v1 has no object wire record, no `n_object` in `Welcome`, and no
  replicated object spawn ([ADR-0031](decisions/0031-server-authoritative-entity-creation.md)).
  Build data keeps `[limits] max_remote_objects` as *to measure* so the number exists when the
  record does. Client-local objects from scripts remain a purely local game call, out of sync
  scope.

### 7.8 Message direction allowlist

Control messages are typed; a `ControlMessage` arriving from the wrong side is dropped and counted as
a violation, never acted on. Fail closed, no reply.

- Client → server allowed: `SeatRequest`, `SeatRelease`, `SpawnFailed`, `EntityCreateRequest`
  (§7.6, denied by default), `ResourceWantList`, `ResourceTransferFailed` (§4.2), `NetEvent`,
  whose events have a direction of their own ([scripting.md](scripting.md) §10.1), and `StateBag` for an
  entity the client simulates ([scripting.md](scripting.md) §10.4). Everything else
  (`PlayerJoined`, `Welcome`, `Reject`, `SeatGranted`, `SeatDenied`, `OwnershipRevoked`,
  `EntitySpawned`, `EntityExit`, `Environment`, `TimeSync`, `ResourceAdvertisement`,
  `ResourceStarted`, `ResourceStopped`, `Convar`) is
  server → client only. Resource file streams (§4.2 class 3) are server → client only; a
  client-opened transfer stream is closed without a reply.
- Server → client: the complement. A server never accepts `SeatRequest` semantics from itself.
- Datagram kinds are direction-fixed already (§5.2): the server never accepts `Snapshot`/`Echo`
  from a client, and a client never accepts `StateUpdate` from the server. Wrong-direction kinds
  are dropped before header decode beyond the kind byte.

## 8. Interest management (R4)

The client can render only a bounded number of peds and vehicles (R4), so each client receives only the
nearest N of each kind. The *ceiling* for N is a game fact and lives in build data (`[limits]`,
measured in M2); the server chooses the actual N at or below that ceiling in `SyncConfig` (§3 Data)
and sends it to the client in `Welcome`. One source per number: build data caps, config chooses,
`Welcome` states:

| Setting | Initial value | Where the number comes from |
|---|---|---|
| `n_ped` | 64 | the 128-player bandwidth sizing of §10 (938 B per snapshot fits two datagrams); the game's own render limit from M2 caps it. Kept by the load test ([scaling.md](scaling.md)); M2 may lower it |
| `n_vehicle` | 16 | same sizing; the D1 scenario needs 3. Kept, as above |
| `cell_size_m` | 100 | a tenth of a typical 500 m view distance, so a nearest-N query touches 3×3 = 9 cells |
| `hysteresis` | 1.2 | enter at radius `r`, leave at `1.2 r`: an entity at the boundary cannot flap under noise |

The goal for the first runs in the game is 64 or more players around one player (owner, 2026-12-26), which is
what `n_ped` already sends. If the game shows fewer without slowing down, the ceiling in the build data goes
down and the nearest ones are shown. 64 players who each drive a car of their own need more than `n_vehicle`.

Selection rules, in order:

1. Always include the client's own entities and everything the client owns.
2. Always include the vehicle the client's ped is in and all its occupants (a passenger needs the car
   before it needs a stranger 40 m away).
3. Include only entities in the same routing bucket (D17; a bucket is a separate world, added in M6).
4. Fill the rest by distance from the focus point — the client's ped, or the camera when detached —
   nearest first, ties broken by `EntityId`, so the choice is deterministic and stable across ticks.
   Places are per kind, but the order is by distance alone: a snapshot that gets too long (§10.4)
   leaves out its last records, and those must be the farthest.
5. Apply hysteresis against the previous set: a member stays while inside `1.2 r`, a newcomer enters
   only inside `r`. With more entities than places, `r` is the distance of the last one that fits;
   otherwise it is `cell_size_m`, the distance a 3×3 query covers in every direction.

How often an entity of the set is sent depends on how far it is (`InterestConfig`, decided at each
selection):

| Setting | Initial value | Meaning |
|---|---|---|
| `full_rate_m` | 15 | no farther than this: every snapshot |
| `far_m` | 30 | farther than this: every `far_every`th |
| `full_rate_count` | 16 | so is one that is not among this many nearest |
| `far_every` | 2 | 10 Hz at 20 Hz; 1 sends everybody in every snapshot |

- What the client is involved with (rules 1 and 2) always has the full rate.
- An entity with the full rate keeps it up to `hysteresis` times farther out.
- The ones sent less often have their turn by their slot, `(seq + slot) % far_every == 0`, so every
  snapshot has about its share.
- One that changes to the full rate is not in the baseline of the other turns yet. It is written in
  full there once, then left out of those turns until that snapshot is acked or one acked after it
  shows it was lost.

Nobody is left out altogether. Not built: a third rate beyond 60 m, which needs a client that smooths
over a longer time for these, and a lower rate behind the player, which needs the direction of the
camera from the client.

Removal: an entity leaving the set gets a reliable `EntityExit` so the client deletes the remote ped
deterministically; a client also drops an entity it has not seen in 60 snapshots (3 s) as a safety net
for a lost `EntityExit`. Entry is the mirror image: an entity entering the set first gets a reliable
`EntitySpawned { entity, kind, model }` (§7.6) so the client knows what to spawn, then its first full
snapshot record. The interest diff therefore drives both messages; snapshot building never invents a
spawn.

Cost and cadence: `SpatialGrid::nearest_where` over 2 048 entities visits ≤ 9 cells and keeps the best
N in the buffer of the caller. It drops entities of another bucket while it searches, so the buffer
never grows and a crowd in another bucket costs one comparison each. The **set is recomputed at 5 Hz**,
not per snapshot: interest changes slowly at walking speed. At 128 clients that is 22 selections per
tick. Measured on a development machine (Apple silicon, one core, not the reference server):

| Bench | Layout | Time | 22 per tick |
|---|---|---|---|
| `grid_nearest_64` | 2 048 peds, 25 m apart | 1.4 µs | |
| `grid_nearest_64_crowded` | 2 048 peds, all in the nine cells | 9.6 µs | |
| `grid_nearest_64_of_4096` | 4 096 peds, 25 m apart | 1.4 µs | |
| `grid_nearest_64_of_4096_crowded` | 4 096 peds, all in the nine cells | 21 µs | |
| `interest_select_2048` | 2 048 entities over 700 m | 13 µs | 0.29 ms |
| `interest_select_2048_crowded` | 2 048 within 100 m, three in four in another bucket | 21 µs | 0.46 ms |

With 128 real sessions the whole interest step takes 0.45 ms of a tick, with 1 024 it takes 1.2 to 1.3 ms
([scaling.md](scaling.md)). It does not bound `n_ped` and `n_vehicle`; the render limit of the game will.

## 9. Interpolation on the observer

Per remote entity the client keeps a ring of timestamped states from the last 8 snapshots (400 ms at
20 Hz) and renders at

```
render_time  = last_server_tick_time − interp_delay
interp_delay = clamp(2 × snapshot_interval + jitter_p95, 2 × interval, 5 × interval)
```

- Two intervals (100 ms initial) because two intervals guarantee three sample points, so a single lost
  snapshot still leaves a bracket to interpolate across.
- `jitter_p95` is measured on the arrival spread of `tick` stamps and clamped, so a bad link widens the
  buffer to at most 250 ms instead of stalling.
- An entity sent in every second snapshot (§8) has samples 100 ms apart, which is what the delay
  covers: it is interpolated like the others, and a single lost snapshot costs it what two cost a near
  one.
- The server sends `interp_delay_ms` in `Welcome`; a client may only widen it, never go below it, so
  both ends agree on what "inside the budget" means.
- Between samples: linear interpolation of position and velocity, shortest-arc interpolation of
  yaw/pitch/roll. Beyond the newest sample: hold for peds, linear velocity extrapolation for up to
  100 ms for vehicles, because a car that keeps moving is a better lie than a car that stops. When a
  sample arrives after that, both blend into it over 100 ms.
- A ped that is in a seat in one of two samples and outside in the other did not go the way between
  them: it is shown at the first until the second.
- A change of `interp_delay` is spread out: the render time runs at most 10 % slower or faster than
  time, so an entity never jumps because the link got worse.
- Two samples more than 400 ms apart are not the ends of one movement (the entity was out of range, or
  simulated here): the older ones are dropped.
- Added display latency for a remote entity: one-way delay (50 ms at 100 ms RTT) + 100 ms buffer =
  150 ms. It is latency, not error: it does not enter the D1 comparison, which compares the owner's log
  with the observer's log at the same server tick.

## 10. Bandwidth per client

Sizes come from §5.2–§5.4. "Moving" means the record carries every field it needs; an idle entity costs
24 bits, so all figures below are worst cases.

### 10.1 Per-message sizes

| Message | Bytes | Bits |
|---|---|---|
| Snapshot header | 11 | 88 |
| Echo header | 10 | 80 |
| StateUpdate header plus input | 20 | 160 |
| Ped record, moving | 10.4 | 83 |
| Ped record, idle | 3.0 | 24 |
| Vehicle record, moving | 16.5 | 132 |
| Vehicle occupancy | 8.5 | 68 |

### 10.2 The D1 case: 8 players (2 real + 6 bots)

Each client sees the other 7 peds and 3 vehicles in range (D1 exercises two players sharing a car and a
third parked nearby).

```
Snapshot      88 + 7 × 83 + 3 × 132 = 88 + 581 + 396 = 1 065 bits = 133 B (134 B with padding)
              133 B × 20 Hz                            = 2 660 B/s
Echo          80 + 83 + 132 = 295 bits = 37 B
               37 B × 30 Hz                            = 1 110 B/s
Control, TimeSync, 8 players                          ≤   200 B/s
Downstream per client                                 = 3 970 B/s ≈ 31.8 kbit/s (3 990 B/s with padding)

StateUpdate   160 + 83 + 132 = 375 bits = 47 B
               47 B × 30 Hz                            = 1 410 B/s
Upstream per client                                   ≈ 1 434 B/s ≈ 11.5 kbit/s

Server at 8 players: egress 31.8 KB/s, ingress 11.5 KB/s,
8 clients × 10 records × 20 Hz = 1.6 k records/s encoded
```

The ≤ 200 B/s control allowance covers `TimeSync` (1 Hz), `Environment` (§4.1: join, changes, 30 s
heartbeat), joins/leaves, seats and `EntitySpawned`/`EntityExit`, amortized over a second. A join
burst (eight spawns at roughly 30 B each) transiently exceeds it; the allowance is a sustained-rate
budget (*initial*; the load test does not count the control stream), not a per-second hard cap, and the reliable stream absorbs the burst.

That fits any home link, so the D1 test runs over a simulated 100 ms / 1 % loss link without ever
touching the loss path.

### 10.3 64 and 128 players

Per-client cost is O(N), not O(players): once the world holds more players than N, the interest set
saturates and the snapshot size stops growing.

```
Snapshot, saturated: 88 + 64 × 83 + 16 × 132 = 88 + 5 312 + 2 112 = 7 512 bits = 939 B
  939 B against TARGET_DATAGRAM_PAYLOAD 640 → two datagrams, same tick, seq and baseline
  939 B × 20 Hz                                       = 18 780 B/s
Echo                                                   =  1 110 B/s
Control, joins, leaves, seats                          ≤    200 B/s
Downstream per client                                  ≈ 20 090 B/s ≈ 160 kbit/s
```

| Players | Downstream per client | Upstream per client | Server egress | Server ingress |
|---|---|---|---|---|
| 8 (D1) | 3 970 B/s | 1 434 B/s | 32 KB/s | 11 KB/s |
| 64 | 20 090 B/s | 1 434 B/s | 1.29 MB/s ≈ 10.3 Mbit/s | 92 KB/s ≈ 0.7 Mbit/s |
| 128 | 20 090 B/s | 1 434 B/s | 2.57 MB/s ≈ 20.5 Mbit/s | 180 KB/s ≈ 1.4 Mbit/s |

The 64 and 128 rows are an upper bound: they assume every ped and vehicle in range moves on
every snapshot, no scripting traffic (M6 adds state bags and events), and 100 % of clients at full
interest. The load test measured 8 000 B/s per client at 128 players, p99 11 700, and 14 000 B/s at p99 with
everybody at one spot ([scaling.md](scaling.md)).

Server CPU share for this, initial: 128 clients × 80 records × 20 Hz = 205 k records/s of encoding and
per-client copy at ≤ 100 ns each = 20.5 ms per second, ≈ 2 % of a core, plus the 30 Hz tick (bench
budget in Tests).

The sizes above send everybody in every snapshot. Entities farther away come half as often (§8). In
the load test with 512 to 1 024 players a snapshot holds 43 records instead of 68 on average, and a
client is sent 25 to 39 % fewer bytes.

Levers if M9 says the budget is wrong, in order: lower `n_ped` (linear), drop remote snapshots to
15 Hz (0.75×), send velocity and health only on change (already the mask's job), cut the ped offset to
11 bits per axis (±8 m at 11 bits is 4 cm, still 12× inside D1).

### 10.4 The ceiling

`budget_bytes_per_s` (20 480, kept by the load test: no run to 1 280 players dropped a record) bounds the datagrams of one client. `sixm-sync::budget`
counts what the simulation hands to the link, without the overhead of QUIC and UDP. Messages of the
control stream are not in it: they must arrive, and have limits of their own.

- The echo always goes out, since the client needs it for its own entities. It is counted first.
- A snapshot gets what is left. When that is too little, it leaves out the records at the end, the most
  distant ones. When it is less than one datagram of 64 bytes, the snapshot is skipped. A record is
  whole or not there, and later snapshots are encoded against what was really sent.
- What a client did not use in the last second it may use at once, so the first full snapshots after a
  join are not cut. After that the budget comes back tick by tick, and a client over its ceiling gets a
  little less in each snapshot instead of everything in one half of the second.

An entity that is left out keeps its last state on the client, and is taken off the screen after 60
snapshots without it (§8). A saturated set of moving entities fits (§10.3), but not when every one of
its 16 vehicles carries passengers as well: that is 136 B more per snapshot.

## 11. Protocol version and compatibility

| Constant | Value | Lives in |
|---|---|---|
| `PROTOCOL` | `0.3` (#559) | `sixm-proto/src/version.rs` |
| ALPN | `sixm/0.3` | same |
| `DEFAULT_PORT` | `30210` UDP (initial; avoids a FiveM server on 30120 on the same host) | `sixm-proto/src/version.rs` |
| `PINNED_BITCODE` | major.minor of the pinned `=` dependency | workspace `Cargo.toml`, mirrored as a const |
| `BUILD_DATA_SCHEMA` | `1` | `sixm-gta6` build data loader |

**Policy: exact match on all three.** A client and a server interoperate only if `PROTOCOL`, the
`bitcode` major.minor and `BUILD_DATA_SCHEMA` all match exactly. There is no negotiation, no downgrade
and no partial compatibility in v1: the wire layout is hand-written and changes often before 1.0, and a
"compatible enough" decoder is how silent state corruption starts ([ADR-0022](decisions/0022-build-identity.md)
applied to the wire).

- A `bitcode` upgrade is a protocol version bump ([ADR-0016](decisions/0016-base-stack.md)). The pin is
  `= x.y.z`, so `cargo update` cannot move it; `sixm-proto/tests/pinned_bitcode.rs` reads `Cargo.lock`
  and fails when the locked version differs from `PINNED_BITCODE`.
- Versions are decided **before** any `bitcode` decode: `Hello` is fixed-layout (§3). The rejection path
  cannot misparse, and an old client never feeds bytes to a new decoder.
- Two independent gates: QUIC ALPN rejects at the TLS layer, `Hello` rejects at the application layer
  with a readable message. ALPN alone would give an opaque TLS error; `Hello` alone would waste a
  handshake on an ancient or hostile client.
- Rejection is loud, per [ADR-0007](decisions/0007-security.md) and `answers-A.md` Q15: a stale
  `sixm-client.dll` fails at connect, never silently.

The rejection text is shown by the launcher and written to the client log:

```
SixM protocol mismatch: server speaks 0.3 (bitcode 0.6), this client speaks 0.2 (bitcode 0.6).
Update the client with the SixM Launcher. Server limit: none.
```

The server logs the same message at `warn` with `session`, `peer` and both versions.

Game build compatibility is a separate axis and a server setting: `net.require_same_build` (default
`true`) rejects a client whose `game_build_timestamp`/`game_build_hash` differ from the server's build
data, because spawn tokens and entity handles are per program (R2). Default `false` becomes allowed once
M9 measures what actually differs.

## Implementation plan

### 1. Crates and modules

Following `00-context.md` §5.3: `lib.rs` holds the crate doc and the re-exports, one module per concept,
no `mod.rs`, names are glossary nouns, `#![forbid(unsafe_code)]` everywhere (networking is entirely
core code), `benches/` for every hot path.

```
crates/core/common/src/
  id.rs              EntityId (20-bit index + 12-bit generation), ClientId, SessionId, Tick

crates/core/proto/src/
  lib.rs             crate doc, re-exports
  error.rs           ProtoError, Result
  version.rs         PROTOCOL, alpn(), PINNED_BITCODE, check_compatible
  limits.rs          MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD, MAX_RECORDS_PER_DATAGRAM
  bitbuf.rs          BitWriter, BitReader
  quant.rs           CoordCodec, AngleCodec, VelocityCodec, MovementState
  handle.rs          EntityHandle (12-bit index + 4-bit generation) and the per-client handle table
  state.rs           PedState, VehicleState, Seat, Occupancy: the plain values the codecs encode
  snapshot.rs        SnapshotHeader, SnapshotEncoder, SnapshotDecoder
  update.rs          StateUpdateHeader, InputFrame, AckWindow, encoder and decoder
  echo.rs            EchoHeader, encoder and decoder
  control.rs         ControlMessage, frame_control, read_control (bitcode, pinned)
  generated/         bitcode-derived control code, header "generated, do not edit"

crates/core/net/src/
  lib.rs
  error.rs           NetError, Result
  config.rs          NetConfig
  transport.rs       Transport, ConnectionLike, Listener: the D16 replacement seam
  quic.rs            QuinnTransport, QuinnConnection: the only module that names quinn types
  identity.rs        Fingerprint, PinStore, PinnedServer: which server key is trusted (security.md §7.3)
  datagram.rs        send and recv with the payload cap, no allocation on receive
  stream.rs          reliable length-prefixed channel
  handshake.rs       Hello/Welcome/Reject state machine
  session.rs         Session, SessionRegistry, admission and the capacity cap
  sim.rs             SimTransport: a seeded slow and lossy link in front of a transport
  auth.rs            TokenVerifier trait, DevAuth, central verifier later (M8)
  queue.rs           SPSC queues between the tokio thread and the simulation thread
  inbox.rs           received datagrams of one client: flood limit, bounded, oldest dropped
  relay.rs           loopback relay, built only if M1 spike 6 fails

crates/core/sync/src/
  lib.rs
  error.rs
  config.rs          SyncConfig: rates, N, limits, budgets, take-back thresholds
  ownership.rs       Owner, Ownership, OwnershipTable: claims, transfer, freeze
  intake.rs          Intake: replays, direction allowlist and control buckets of one session
  validate.rs        Verdict, validate_update, speed/teleport/state checks
  create.rs          Creator: which entities may be created, by the config, scripts or clients (§7.6)
  environment.rs     Environment: time of day and weather per bucket (§4.1)
  players.rs         Players: runs all of this for every player, bytes in and bytes out
  replica.rs         Replica: the client's mirror of its handles, snapshots and echoes
  interest.rs        InterestSet, selection with hysteresis and the bucket filter, announcements
  baseline.rs        BaselineRing, ack window, baseline lookup
  delta.rs           write_record: one entity's delta against a baseline
  snapshot.rs        SnapshotBuilder: per-client snapshot assembly and datagram striping
  budget.rs          BandwidthBudget: per-client accounting and the ceiling
  clock.rs           TickClock: which tick the server is in, never ahead of it; TickTime
  interpolation.rs   InterpolationBuffer, InterpolationClock, sampling and extrapolation

crates/core/world/src/
  lib.rs
  error.rs
  entity.rs          EntityKind, generations, free list, handle allocation
  store.rs           World: structure-of-arrays columns
  grid.rs            SpatialGrid: bucketed nearest-N queries
  player.rs          PlayerRecord, focus point, routing bucket, session binding
  tick.rs            WorldTick: drain queues, apply validated updates, advance

crates/core/client/src/
  lib.rs
  error.rs
  config.rs          ClientConfig
  environment.rs     the server's time of day and weather applied to the game (§4.1)
  connect.rs         ConnectState machine over sixm-net
  body.rs            how an entity gets into the game and out of it: spawns in flight, retries
  position_log.rs    what the exit test compares: own and shown positions per tick
  local.rs           the ped of this player: who simulates it, echo reconciliation
  sent.rs            the last updates, until their echo
  session.rs         Session: server parameters, replica, tick clock
  entity.rs          RemoteEntities: table, spawn and despawn through game-api, moves per frame
  ownership.rs       Client-side ownership and seat state
  frame.rs           ClientFrame: one call per game frame, drains queues, drives game-api; the bot too
  pace.rs            which frames of the game simulate a tick
  metrics.rs         ClientMetrics: entities, snapshot sizes and the rates of the link
  queue.rs           SPSC queues between the net thread and the game thread
  script.rs          ClientScripts: the scripts of this client, one tick per game frame
  script/game.rs     what they reach of the game, and the ids they know its entities by
  script/spawns.rs   the entities they make: in line, in the game's hands, there

apps/bot/src/
  main.rs            wiring only
  args.rs            the command line
  run.rs             session bring-up, what a session does with each event, outcome
  play.rs            one bot or several against a server, and the files of each
  live.rs            what comes next in real time: the network, the next tick
  bot.rs             one player without a socket: what it hears, what it says each tick
  scenario.rs        scripted scenarios: idle, walk, vehicle_roundtrip, join_leave, d1, cheats, events, load_step, load_spot
  scenario/ride.rs   two bots that share a car
  scenario/cheat.rs  modified clients: a flood, old updates, a ped that leaps
  replay.rs          --replay driver: VirtualClock, ReplayTransport, digest, exit codes
  capture.rs         --record wiring
  report.rs          metrics.jsonl, summary.json, position-log teardown
  loadtest.rs        wiring only: connections into sixm-telemetry::loadtest (M9)

crates/core/game-api/src/
  fake.rs            FakeGame behind feature "fake": headless Game implementation
crates/core/proto/benches/     bitbuf, quant, record encode and decode
crates/core/net/benches/       datagram send, stream framing
crates/core/sync/benches/      validate, interest, snapshot build, interpolation
crates/core/world/benches/     tick, grid, apply
crates/core/client/benches/    frame at 80 entities
```

`FakeGame` in `sixm-game-api` behind a `fake` feature is deliberate: `apps/` holds no logic (rule 6),
and the fake has three callers (client-core tests, `sixm-bot`, M6 headless resource tests), so it
belongs in the crate whose traits it implements. Rejected for now: a separate `sixm-fake-game` crate
(YAGNI below a few hundred lines; split in M9 if it grows).

`apps/bot/src/loadtest.rs` wires connections and nothing else (rule 6): the step-up decision (which
budget broke, when it has been broken for 30 consecutive seconds, the next step and the last good
step) and the `summary.json` schema live in `crates/core/telemetry/src/loadtest.rs`.

### 2. Public interfaces

```rust
// sixm-common::id
pub struct EntityId(u32);                  // index 20 bits, generation 12 bits
impl EntityId {
    pub fn new(index: u32, generation: u16) -> Option<Self>;
    pub fn index(self) -> u32;
    pub fn generation(self) -> u16;
}
pub struct ClientId(pub u16);
pub struct SessionId(pub u32);
pub struct Tick(pub u32);

// sixm-proto::bitbuf
pub struct BitWriter<'a>;
impl<'a> BitWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self;
    pub fn write_bits(&mut self, value: u32, bits: u8) -> Result<()>;
    pub fn write_signed(&mut self, value: i32, bits: u8) -> Result<()>;
    pub fn write_bytes(&mut self, bytes: &[u8]) -> Result<()>;
    pub fn bit_len(&self) -> u32;
    pub fn finish(self) -> Result<&'a [u8]>;
}
pub struct BitReader<'a>;
impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self;
    pub fn read_bits(&mut self, bits: u8) -> Result<u32>;
    pub fn read_signed(&mut self, bits: u8) -> Result<i32>;
    pub fn read_bytes(&mut self, out: &mut [u8]) -> Result<()>;
    pub fn bits_left(&self) -> u32;
}

// sixm-proto::quant
pub struct CoordCodec { pub bits: u8, pub range: f32 }   // signed, symmetric about zero
impl CoordCodec {
    pub const PED_REL: Self;        // 12 bits, ±16 m
    pub const VEHICLE_REL: Self;    // 14 bits, ±256 m
    pub const ABSOLUTE: Self;       // 23 bits, ±41 943 m
    pub const fn step(&self) -> f32;
    pub fn encode(&self, metres: f32) -> i32;
    pub fn decode(&self, quantized: i32) -> f32;
}
pub struct AngleCodec { pub bits: u8 }                   // full 2π, wrapping
impl AngleCodec {
    pub const PED_YAW: Self;        // 12
    pub const VEHICLE: Self;        // 10
    pub fn encode(&self, radians: f32) -> u32;
    pub fn decode(&self, quantized: u32) -> f32;
}
pub struct VelocityCodec { pub bits: u8, pub range: f32 }
impl VelocityCodec {
    pub const VEHICLE: Self;        // 10 bits, ±128 m/s
    pub fn encode(&self, mps: f32) -> i32;
    pub fn decode(&self, q: i32) -> f32;
}

// sixm-proto::version
pub struct ProtocolVersion { pub major: u8, pub minor: u8 }
pub const PROTOCOL: ProtocolVersion;
pub fn alpn() -> &'static [u8];
pub fn encode_version(v: ProtocolVersion) -> u16;
pub fn decode_version(raw: u16) -> ProtocolVersion;
pub fn check_compatible(client: ProtocolVersion, server: ProtocolVersion,
                        client_bitcode: u16, server_bitcode: u16) -> Result<(), Incompatible>;

// sixm-proto::datagram   (one encoder and one decoder, generic over the three headers)
pub enum DatagramKind { StateUpdate, Snapshot, Echo }
impl DatagramKind { pub fn of(bytes: &[u8]) -> Result<Self>; }
pub struct DatagramEncoder<'a, H>;                 // BitWriter over the caller's buffer
impl<'a, H: DatagramHeader> DatagramEncoder<'a, H> {
    pub fn new(buf: &'a mut [u8], header: &H) -> Result<Self>;
    pub fn free_bits(&self) -> u32;
    /// The state the receiver will hold, to keep as the next baseline; None when the record does
    /// not fit and the caller starts the next datagram.
    pub fn write_ped(&mut self, handle: EntityHandle, now: &PedState, base: Option<&PedState>)
        -> Result<Option<PedState>>;
    pub fn write_vehicle(&mut self, handle: EntityHandle, now: &VehicleState,
                         base: Option<&VehicleState>) -> Result<Option<VehicleState>>;
    pub fn finish(self) -> Result<&'a [u8]>;
}
pub struct DatagramDecoder<'a, H>;
impl<'a, H: DatagramHeader> DatagramDecoder<'a, H> {
    pub fn new(bytes: &'a [u8]) -> Result<Self>;
    pub fn header(&self) -> &H;
    /// `baseline` gives the kind and baseline state of a handle; Ok(None) = clean end.
    pub fn next(&mut self, baseline: impl FnOnce(EntityHandle) -> Option<Baseline<'_>>)
        -> Result<Option<Record>>;
}

// sixm-proto::snapshot, update, echo   (SnapshotEncoder<'a> = DatagramEncoder<'a, SnapshotHeader>, ...)
pub struct SnapshotHeader { pub tick: Tick, pub seq: SnapshotSeq, pub baseline: Option<SnapshotSeq>,
                            pub part: u8, pub is_last: bool }
pub struct InputFrame { pub move_axis: [f32; 2], pub camera: [f32; 2], pub buttons: u16, pub tick: Tick }
pub struct AckWindow { pub newest: SnapshotSeq, pub bits: u8 }
pub struct StateUpdateHeader { pub tick: Tick, pub ack: AckWindow, pub input: InputFrame }
pub struct EchoHeader { pub tick: Tick, pub ack_snapshot_seq: SnapshotSeq, pub ack_input_seq: u16 }

// sixm-proto::control
pub enum ControlMessage {
    Hello(Hello), Welcome(Welcome), Reject(Reject),
    PlayerJoined { session: SessionId, name: String },
    PlayerLeft { session: SessionId, reason: LeaveReason },
    EntityExit { entity: EntityId },
    SeatRequest { vehicle: EntityId, seat: Seat },
    SeatRelease { vehicle: EntityId, seat: Seat },
    SeatGranted { vehicle: EntityId, seat: Seat, vehicle_owner: Owner },
    SeatDenied { vehicle: EntityId, seat: Seat, reason: DenyReason },
    OwnershipRevoked { entity: EntityId, reason: TakebackReason },
    TimeSync { server_tick: Tick, client_tick: Tick },
    EntitySpawned { entity: EntityId, kind: EntityKind, model: u64 },  // §7.6, on interest entry
    EntityCreateRequest { kind: EntityKind, model: u64, position: [f32; 3], heading: f32 }, // client -> server, default deny
    EntityCreateDenied { reason: CreateDenyReason },                    // Disabled | CapReached | ModelNotAllowed | OutOfBounds | RateLimited
    SpawnFailed { entity: EntityId },                                   // client -> server (§4 flows)
    Environment { version: u32, minute_of_day: u16, weather: u16 },     // §4.1, server -> client only
    ResourceAdvertisement(AdvertisedResource),                          // §4.2 class 1, server -> client only
    ResourceWantList { wants: Vec<ResourceWant> },                      // §4.2 class 2, client -> server only
    ResourceTransferFailed { resource: String, digest: [u8; 32],         // §4.2 class 4, client -> server only
                             file: Option<String>, reason: TransferFailReason },
    ResourceStarted { resource: u32, name: String },                    // scripting.md §10.1, server -> client only
    ResourceStopped { resource: u32 },                                  // server -> client only
    NetEvent { resource: u32, event: u32, payload: Vec<u8> },            // both; payload <= MAX_EVENT_PAYLOAD
    StateBag { bag: BagScope, key: String, value: Option<BagValue> },    // both; value <= MAX_BAG_VALUE, None clears
    Convar { name: String, value: Option<String> },                     // scripting.md §10.6, server -> client only
}

/// Whose state a bag holds.
pub enum BagScope { Global, Player(u32), Entity(u32) }

/// One value: what a script can put into a payload (scripting.md §2.4).
pub enum BagValue {
    Boolean(bool), Int(i64), Float(f64), Text(String), Position([f32; 3]), Entity(u32), Player(u32),
    Texts(Vec<String>), Ints(Vec<i64>), Entities(Vec<u32>),
}
pub struct AdvertisedResource { // §4.2: one resource, one or more paginated frames (part of parts)
    pub name: String, pub version: String, pub package_digest: [u8; 32],
    pub key_id: Option<String>, pub signature: Option<Vec<u8>>,
    pub capabilities: Vec<String>, pub files: Vec<AdvertisedFile>,
    pub part: u32, pub parts: u32,
}
pub struct AdvertisedFile { pub path: String, pub size: u64, pub sha256: [u8; 32] }
pub struct ResourceWant { pub package_digest: [u8; 32], pub files: Vec<WantFile> }  // §4.2 class 2
pub struct WantFile { pub path: String, pub have: u64 }  // have = staged bytes under a matching header; 0 = fresh
pub enum TransferFailReason {  // §4.2 class 4
    HashMismatch { expected: [u8; 32], actual: [u8; 32] }, SignatureFailed,
    OverCap(CapKind), Truncated,
}
pub enum CapKind { File, PackageFiles, PackageBytes, ServerTotal }
// §4.2 class 3: header frame on the per-file reliable stream, then raw bytes in offset order.
pub struct ResourceFileHeader { pub package_digest: [u8; 32], pub path: String,
                                pub size: u64, pub sha256: [u8; 32], pub offset: u64 }
pub fn frame_control(msg: &ControlMessage, out: &mut [u8]) -> Result<usize>;
pub fn read_control(bytes: &[u8]) -> Result<ControlMessage>;

// sixm-net::transport
pub trait Transport: Send + Sync + 'static {
    type Conn: ConnectionLike;
    fn listen(&self, addr: SocketAddr) -> impl Future<Output = Result<Listener<Self::Conn>>>;
    fn connect(&self, addr: SocketAddr, alpn: &[u8]) -> impl Future<Output = Result<Self::Conn>>;
}
pub trait ConnectionLike: Send + Sync + Clone + 'static {
    fn max_datagram_payload(&self) -> usize;
    fn send_datagram(&self, payload: &[u8]) -> Result<()>;             // unreliable
    fn recv_datagram(&self) -> impl Future<Output = Result<Datagram>>;
    fn open_stream(&self) -> impl Future<Output = Result<Stream>>;     // reliable
    fn accept_stream(&self) -> impl Future<Output = Result<Stream>>;
    fn remote_address(&self) -> SocketAddr;
    fn close_with(&self, code: u32, reason: &str);                     // after Stream::finish
    fn closed(&self) -> impl Future<Output = Closed>;
    fn take_half_open(&self) -> Option<HalfOpen>;                      // §2.4 stub, held until admission
}

// sixm-net::handshake
pub async fn accept<C: ConnectionLike>(conn: &C, registry: &Mutex<SessionRegistry>,
    settings: &ServerSettings, now: impl Fn() -> Tick) -> Result<Accepted, HandshakeError>;
pub async fn join<C: ConnectionLike>(conn: &C, hello: &Hello, limit: Duration)
    -> Result<Joined, JoinError>;

// sixm-net::session
pub struct SessionRegistry;
impl SessionRegistry {
    pub fn new(config: NetConfig, verifier: Box<dyn TokenVerifier>) -> Self;
    pub fn capacity(&self) -> usize;
    pub fn len(&self) -> usize;
    pub fn try_admit(&mut self, hello: &Hello, peer: SocketAddr) -> Result<Admission, Rejection>;
    pub fn remove(&mut self, session: SessionId) -> Option<Session>;
}
pub enum Rejection {
    Protocol(Incompatible), Malformed(ProtoError), Capacity { limit: u16 },
    Build { client: BuildId, server: BuildId }, Auth, Banned { reason: String, expires_at: u64 },
}

// sixm-sync::ownership and validate
/// The state itself is in the world's columns; the table decides it.
pub struct OwnershipTable;
impl OwnershipTable {
    pub fn new(config: OwnershipConfig) -> Self;
    pub fn accept_update(&mut self, world: &mut World, id: EntityId, client: ClientId,
                         update: &StateClaim) -> bool;
    /// Answered by the next `tick`, so that the order of arrival decides nothing.
    pub fn request_seat(&mut self, client: ClientId, vehicle: EntityId, seat: Seat, out: &mut Vec<Notice>);
    pub fn release_seat(&mut self, world: &mut World, client: ClientId, vehicle: EntityId, seat: Seat);
    pub fn freeze(&mut self, world: &mut World, id: EntityId, reason: TakebackReason, now: Tick,
                  out: &mut Vec<Notice>);
    pub fn tick(&mut self, world: &mut World, now: Tick, out: &mut Vec<Notice>);
    pub fn disconnect(&mut self, world: &mut World, record: PlayerRecord, now: Tick) -> Option<EntityId>;
    pub fn rejoin(&mut self, previous: SessionId, client: ClientId, session: SessionId, now: Tick)
        -> Option<PlayerRecord>;
}
pub struct Notice { pub client: ClientId, pub message: ControlMessage }  // for the control stream
pub enum Verdict { Accept, Drop, Reject(RejectReason), Takeback(TakebackReason), Disconnect }
pub struct Validator;                             // counts per entity and per client
impl Validator {
    pub fn new(limits: Limits, rejects: Counter) -> Self;
    /// Checks one record against the world and, when every rule allows it, applies it.
    pub fn receive(&mut self, world: &mut World, table: &mut OwnershipTable, update: &Update,
                   now: Tick, out: &mut Vec<Notice>) -> Verdict;
    pub fn forget(&mut self, client: ClientId);
}

// sixm-sync::interest
pub struct InterestConfig { pub hysteresis: f32, pub every_ticks: u32, pub exclude_ticks: u32 }   // N is in SnapshotConfig
pub struct InterestSet;
impl InterestSet {
    pub fn new(snapshot: &SnapshotConfig, config: InterestConfig) -> Self;
    pub fn is_due(&self, client: ClientId, now: Tick) -> bool;               // 5 Hz, clients spread
    pub fn select(&mut self, world: &World, occupants: &Occupants, viewer: &PlayerRecord)
        -> &InterestDiff;                                                    // entered, left
    pub fn members(&self) -> &[EntityId];                                    // most important first
}

// sixm-sync::baseline and snapshot
pub struct BaselineRing;                          // 32 snapshots of per-entity state, newest first
impl BaselineRing {
    pub fn push(&mut self, seq: SnapshotSeq, sent: &[Sent]);
    pub fn ack(&mut self, window: AckWindow);
    pub fn newest_acked(&self) -> Option<SnapshotSeq>;
    pub fn baseline(&self, seq: SnapshotSeq) -> Option<&Snapshot>;   // then Snapshot::state(handle)
    pub fn remove(&mut self, handle: EntityHandle);                  // on EntityExit
}
pub struct SnapshotBuilder;
impl SnapshotBuilder {
    pub fn begin(&mut self, tick: Tick, baseline: Option<SnapshotSeq>) -> SnapshotHeader;
    /// One builder per client. `send` gets each datagram; `sent` then lists the states the client
    /// will hold, which the ring keeps.
    pub fn write_datagrams(&mut self, header: &SnapshotHeader, view: &View<'_>,
                               baseline: impl Fn(EntityHandle) -> Option<EntityState>,
                               send: impl FnMut(&[u8])) -> Result<SnapshotStats>;
    pub fn sent(&self) -> &[Sent];
}

// sixm-sync::interpolation
pub struct InterpolationBuffer;                   // at most 8 samples per entity, ring
impl InterpolationBuffer {
    pub fn push(&mut self, tick: Tick, state: &EntityState);
    /// Goes on from one call to the next: after a stall it blends.
    pub fn sample(&mut self, at: TickTime) -> Option<Shown>;    // Shown { at, state, source }
    pub fn depth(&self, at: TickTime) -> usize;
}
pub struct InterpolationClock;                    // one per session: jitter is of the link
impl InterpolationClock {
    pub fn observe_arrival(&mut self, tick: Tick, now_us: i64);
    pub fn render_time(&mut self, now_us: i64) -> TickTime;
    pub fn delay_ms(&self) -> f32;
}

// sixm-sync::budget
pub struct BandwidthBudget;                       // one per client, §10.4
impl BandwidthBudget {
    pub fn new(ceiling: u32, now: Tick) -> Self;
    pub fn advance(&mut self, now: Tick);         // once per tick
    pub fn sent(&mut self, bytes: usize);
    pub fn left(&self) -> usize;                  // the room of the next snapshot
    pub fn last_second(&self) -> u32;
}

// sixm-world::store and grid
pub struct World;                                 // SoA columns, see part 3
impl World {
    /// Server-authoritative creation (§7.6): caps and the model allowlist are
    /// checked by the caller before this allocates; a cap hit is an error, never an eviction.
    pub fn spawn(&mut self, kind: EntityKind, model: u64, pos: [f32; 3],
                 heading: f32, bucket: u16) -> Result<EntityId, SpawnError>;
    pub fn despawn(&mut self, id: EntityId) -> bool;
    pub fn kind(&self, id: EntityId) -> Option<EntityKind>;
    pub fn position(&self, id: EntityId) -> Option<[f32; 3]>;   // one getter per column
    pub fn apply(&mut self, id: EntityId, update: &StateClaim, tick: Tick) -> Result<Applied>;
    pub fn set_ownership(&mut self, id: EntityId, owner: Owner, state: Ownership) -> Result<()>;
    pub fn set_player(&mut self, id: EntityId, player: Option<ClientId>) -> Result<()>;
    pub fn attach(&mut self, id: EntityId, vehicle: EntityId, seat: Seat) -> Result<()>;
    pub fn detach(&mut self, id: EntityId) -> Result<()>;
    pub fn set_violations(&mut self, id: EntityId, count: u8) -> Result<()>;
    pub fn grid(&self) -> &SpatialGrid;            // kept current by spawn, apply and despawn
    pub fn rebuild_grid(&mut self);
}
pub struct Neighbor { pub entity: EntityId, pub distance_sq: f32 }
pub struct SpatialGrid;
impl SpatialGrid {
    pub fn insert(&mut self, id: EntityId, kind: EntityKind, pos: [f32; 3]);
    pub fn remove(&mut self, id: EntityId);
    /// Searches the 3x3 cells around `center`: complete up to one cell size, no further than two.
    pub fn nearest(&self, center: [f32; 3], kind: EntityKind, want: usize, out: &mut Vec<Neighbor>) -> usize;
    pub fn nearest_where(&self, center: [f32; 3], kind: EntityKind, want: usize, accept: impl Fn(EntityId) -> bool, out: &mut Vec<Neighbor>) -> usize;
}

// sixm-world::tick
pub struct PendingUpdate { pub entity: EntityId, pub claim: StateClaim, pub tick: Tick }
pub struct WorldTick;
impl WorldTick {
    /// `inbound` drains the queue, which `sixm-net` owns and this crate must not know.
    pub fn advance(&mut self, now: Tick, inbound: impl IntoIterator<Item = PendingUpdate>) -> TickStats;
}

// sixm-client-core::frame
pub struct ClientFrame;
impl ClientFrame {
    pub fn new(config: ClientConfig) -> Self;
    pub fn advance(&mut self, game: &mut dyn Game, now: Instant) -> FrameStats;
    pub fn on_datagram(&mut self, bytes: &[u8]);
    pub fn on_control(&mut self, msg: ControlMessage, game: &mut dyn Game);
}
```

### 3. Data

**`World` columns** (structure of arrays, D15). Capacity 2 048 entities:

| Column | Type | B/entity |
|---|---|---|
| `generation` | `Vec<u16>` | 2 |
| `kind` | `Vec<EntityKind>` (`repr(u8)`) | 1 |
| `model` | `Vec<u64>` | 8 |
| `position` | `Vec<[f32; 3]>` | 12 |
| `velocity` | `Vec<[f32; 3]>` | 12 |
| `rotation` | `Vec<[f32; 3]>` (yaw, pitch, roll) | 12 |
| `speed` | `Vec<f32>` | 4 |
| `movement` | `Vec<MovementState>` (`repr(u8)`) | 1 |
| `health` | `Vec<u8>` | 1 |
| `flags` | `Vec<u8>` | 1 |
| `owner` | `Vec<Owner>` (`repr(u32)`) | 4 |
| `ownership_state` | `Vec<Ownership>` | 8 |
| `player` | `Vec<Option<ClientId>>` | 4 |
| `attached_to` | `Vec<Option<EntityId>>` | 8 |
| `seat` | `Vec<Option<Seat>>` | 1 |
| `bucket` | `Vec<u16>` | 2 |
| `last_update_tick` | `Vec<Tick>` | 4 |
| `violations` | `Vec<u8>` | 1 |
| **total** | | **86 B**, 88 B with padding |

2 048 entities ≈ 176 KB at the padded 88 B (172 KB at the bare 86 B). That number, against a per-entity
struct with pointers plus an ECS archetype set, is the concrete reason for SoA in D15.

**Per-client encoder state:** 2 × `MAX_DATAGRAM_PAYLOAD` scratch = 2 304 B, plus a `BaselineRing` of 32
snapshots × up to 80 entries × 24 B ≈ 61 KB: 64 peds of 20 B and 16 vehicles of 36 B, kept as wire codes.
At 128 clients that is ≈ 8 MB of baseline history, the dominant server RAM cost of this design, which is
why the ring is 32 and not 128 (initial; a link with a long delay decides).

**Handshake bytes on the wire** (developer mode, no token):

```
49 58 4D 36                   magic "SixM"
02 00                         protocol 0.2
06 00                         bitcode 0.6
01 00 00 00                   client version 0.1
DC 7A F7 6A                   game build timestamp 1794606036
<8 bytes>                     truncated image hash
05 62 6F 74 2D 31             dev_name_len 5, "bot-1"
```

**`SyncConfig`** (TOML; the `[net]` section of the server config):

```toml
[net]
bind = "0.0.0.0:30210"     # DEFAULT_PORT, §11
tick_hz = 30               # fixed by D15
snapshot_hz = 20           # §4
interp_delay_ms = 100      # §9, two snapshot periods
n_ped = 64                 # server choice, capped by build-data [limits]; §8
n_vehicle = 16
interest_hz = 5            # §8
require_same_build = true  # §11
game_build = "1794606036-7e4cf638cd8febe3"  # the server's build, §11; unset = not checked, with a warning
budget_bytes_per_s = 20480 # §10.4
spawn_position = [655.6, 369.7, 5.5]  # where new players appear, in metres
allow_client_create = false       # §7.6: client entity creation, default deny
max_vehicles_per_bucket = 256     # §7.6, initial
max_server_peds_per_bucket = 128  # §7.6, initial
build_data = "1794606036-7e4cf638cd8febe3.toml"  # §7.6: adds [models], gives [seats]; relative to this file
allowed_models = ["sultan", "brigade"]            # §7.6: operator list; unset = every model
```

### 4. Flows

**Connect (success).**

1. `sixm-client-core::connect` builds `Hello` from build data
   ([ADR-0022](decisions/0022-build-identity.md)) plus the join ticket of an account or the name of a guest.
2. `sixm-net` opens the QUIC connection with ALPN `sixm/0.3`, opens stream 0, writes `Hello`.
3. `SessionRegistry::try_admit` checks in order: protocol and bitcode (`check_compatible`), build id
   when `require_same_build`, join ticket or dev name, capacity.
4. On `Admission` the server writes `Welcome`, allocates the session, asks `WorldTick` to spawn the
   player's ped, and marks the session for a full snapshot on the next snapshot tick.
5. The client stores the server parameters, resets its tick clock from `server_tick`, and waits for the
   first snapshot. The game thread never blocks; it polls `ClientFrame::advance`.

Failures: a TLS failure returns `NetError::Transport`, retried by the launcher three times 1 s apart
(initial). A `Reject` is one variant of `ConnectError` per code, with the server's message, shown verbatim by the launcher
and logged. No retry on a rejection: neither the versions nor the capacity change by retrying.

```mermaid
sequenceDiagram
    participant C as sixm-client-core
    participant N as sixm-net client
    participant R as sixm-net server
    participant W as WorldTick
    C->>N: connect with address and Hello
    N->>R: QUIC connect ALPN sixm/0.3, stream 0 Hello
    R->>R: check_compatible, build, token, capacity
    alt admitted
        R->>W: spawn the player ped
        R-->>N: Welcome with rates and N
        N-->>C: connected with server parameters
        W-->>N: full snapshot on the next snapshot tick
    else rejected
        R-->>N: Reject with code and message
        N-->>C: ConnectError Rejected
    end
```

**Reject on version mismatch.**

1. `Hello` is read with the fixed-layout reader; `protocol` 0.1 arrives at a 0.2 server.
2. `check_compatible` returns `Incompatible::Protocol` before any `bitcode` decode.
3. The server writes `Reject { code: 0x10, server_protocol: 0x0002, server_bitcode, limit, message }`,
   closes the stream, then closes the connection with `0x10`.
4. The client maps the code to `ConnectError::ProtocolMismatch` and logs both versions; the launcher
   shows the §11 message with an update button.
5. If the rejection write itself fails (client gone), the server logs at `debug` and drops the session:
   nothing to retry, no state was created.
6. The same path carries `0x11` capacity (message names the number of places), `0x12`
   build, `0x13` auth, `0x14` banned.

**Spawn a remote player.**

1. `WorldTick` spawns the ped server-side (`owner = Client(new)`) and inserts it into the grid.
2. On the next 5 Hz interest pass, every client whose set now contains the ped gets it in its
   interest diff.
3. On that client's next snapshot tick the record is written **in full** (absolute position, yaw,
   movement, speed, health) because the handle is new; the handle comes from that client's handle table
   (index from the free list, generation from the row).
4. On receipt `sixm-client-core` allocates the display entity through `sixm-game-api`, which in
   `sixm-gta6` is the async create path (R2): `REQUEST_MODEL`, wait `HAS_MODEL_LOADED`, create, poll
   each tick, then apply the transform. The entity stays invisible until the create completes, so the
   spawn appears up to 1.5 s late (open question 3).
5. The ped is simulated by its owner from then on; the observer interpolates (§9) and only calls
   display-side game-api functions.
6. Failure: model request fails or the create task leaks a pin (R2) → the client logs, retries once,
   then reports `SpawnFailed` on the control stream, at most once per second (§2.4); the server removes
   the entity from that client's interest set and does not retry for 10 s. What the client simulates
   itself, its own ped first, stays in the set whatever it reports. A spawn that completes after the
   client gave it up is deleted.

**Server spawns a vehicle (config, server script, or client request).**

1. Source: startup config (`[[spawn]]`, §7.6), a server script host call (M6), or a client
   `EntityCreateRequest`. The server resolves the model name/id against the build-data allowlist.
2. Checks, before any allocation: kind is `ped`/`vehicle`; model allowed; position in bounds; bucket
   (config, or the requester's own); per-bucket and world caps not reached; for a client request,
   `allow_client_create` is on and its rate bucket has a token. Any failure: no entity,
   `EntityCreateDenied` to the requester only (client source only), counted, done.
3. `World::spawn` allocates the `EntityId`, writes the `model` column, owner `Held(Server)`, inserts
   into the grid. The D1 test's shared car and parked car enter the world here, before any client
   connects.
4. On the next 5 Hz interest pass, each client whose set gains the vehicle gets
   `EntitySpawned { entity, kind: Vehicle, model }` on the control stream, then a full snapshot
   record (absolute transform) on its next snapshot tick.
5. The client spawns the display vehicle through the async create path (R2) with that model, then
   interpolates. An unknown model id is `SpawnFailed` (§4 "Spawn a remote player" item 6), never a
   guessed spawn.
6. A driver claim is then an ordinary `SeatRequest` (§7.2). A client-created vehicle (flag on) is
   born `Free`/`Held(Server)` like any other: creation grants no ownership by itself.

**Enter a vehicle as driver.**

1. The client predicts nothing: it sends `SeatRequest { vehicle, seat: Driver }` and keeps walking,
   running the game's own enter animation locally as a display detail.
2. The server checks existence, `Ownership` (`Free`, `Held(Server)`, or a silent owner), 3 m to a door,
   same bucket.
3. Grant: `OwnershipTable::claim` → vehicle `Transferring { from: previous, to: requester }`;
   `SeatGranted { vehicle, seat: Driver, vehicle_owner: Client(requester) }` to the requester;
   `OwnershipRevoked { entity: vehicle, reason: Handover }` to the previous owner if any; the occupancy
   change goes out in the next snapshot to observers.
4. The requester starts simulating the vehicle (game physics runs on its client) and uploads vehicle
   state at 30 Hz; its ped becomes `attached_to = vehicle` and stops sending transforms.
5. The old owner stops simulating on `OwnershipRevoked` and switches that vehicle to interpolated
   display. Until the message arrives (≤ 1 RTT) both simulate; the server accepts only the new owner's
   records, so the conflict is invisible.
6. Failure: `SeatDenied { reason: TooFar | Occupied | WrongBucket | NoDriver }` → the client shows the
   game's own "cannot enter" feedback and keeps its ped free. If the exchange times out (1 s) the client
   abandons the attempt and hides the prompt; a late grant is still honoured, because it carries the
   tick and the ped is still in range.

**Enter a vehicle as passenger.**

1. Same request with `seat: FrontRight`.
2. Grant: the vehicle's owner **does not change**. `SeatGranted { vehicle, seat: FrontRight,
   vehicle_owner: Client(driver) }` goes to the passenger, and an occupancy change reaches the driver
   and every observer through the snapshot.
3. The passenger's ped becomes attached server-side: position is derived from the vehicle transform and
   the build-data seat offset. The passenger client stops sending ped transforms and sends `movement`
   and `flags` only; its local ped is moved by the game's own attach.
4. Observers derive the same transform, so a passenger costs 8 bits per snapshot for the seat mask plus
   16 bits when an occupant handle changes.
5. Failure: the seat is taken, or the vehicle's owner is silent and a grant would leave the vehicle
   unowned (a passenger cannot own it) → `SeatDenied { reason: NoDriver }`.

**Ownership take-back.**

1. `Validator::receive` sees the third violation in 30 ticks (§7.3).
2. `OwnershipTable::freeze` → `Frozen { until: tick + 60, wronged: true }`; the server sends
   `OwnershipRevoked { entity, reason: Speed }` to the offender and writes the server's last accepted
   state into the next snapshot for everyone in range.
3. The offender switches that entity to display-only and applies the corrected transform, so its own
   screen jumps back. Visible and intentional.
4. After 60 ticks the entity is `Held(Server)`; ownership is offered back only after three consecutive
   updates that agree within the teleport allowance. A repeat offender stays `Held(Server)` for the
   session and is counted in the metrics ([observability.md](observability.md) owns the counters).
5. Failure: the revoked client is already gone → a ped is despawned through the disconnect path
   (§7.5); a vehicle stays `Held(Server)` and claimable (§7.5, §7.6 despawn only). A legal respawn teleport (a `dead` to `idle` transition within
   2 s) is classified as legal, so a false positive needs a second signal.

**Disconnect and rejoin.**

1. QUIC idle timeout or `CONNECTION_CLOSE` → `SessionRegistry::remove`; `WorldTick` receives
   `SessionLost` on the inbound queue.
2. Server: peds owned by the session get `EntityExit` (reliable) to their interest sets and are
   despawned; owned vehicles become `Held(Server)` and frozen; the session record is kept 30 s with its
   last tick.
3. Clients delete the remote ped; a client that was a passenger in that ped's vehicle gets the
   occupancy change and is released from the seat.
4. Rejoin inside 30 s: the new session reattaches to the player record, spawns a ped at the stored
   position, and is admitted to a full snapshot immediately. Outside 30 s: a fresh player, a fresh ped,
   no history.
5. Failure: a client never got `EntityExit` → it drops the ped after 60 unseen snapshots (§8). The
   server never noticed the disconnect (half-open connection) → QUIC idle timeout closes it, and the
   15-tick owner silence rule has already frozen the ped, so nothing runs away.

### 5. Work order

Sizes: S = one issue, M = one or two issues for one person plus AI within 1–3 days.

| # | Step | Milestone | Size |
|---|---|---|---|
| 1 | `sixm-common::id`: `EntityId` with index and generation, `ClientId`, `SessionId`, `Tick`, handle table with a free list | M3 | S |
| 2 | `sixm-proto::bitbuf`: writer and reader, unit and property tests, one fuzz target | M3 | S |
| 3 | `sixm-proto::quant`: coord, angle and velocity codecs, round-trip property tests against §5.3–§5.4 | M3 | S |
| 4 | `sixm-proto::version` plus `limits`, the `Cargo.lock` pin test, ALPN | M3 | S |
| 5 | `sixm-proto::control`: `Hello`/`Welcome`/`Reject`, fixed and bitcode framing, size tests | M3 | S |
| 6 | `sixm-proto::snapshot` + `update` + `echo`: ped and vehicle records, encode and decode, benches | M3 | M |
| 7 | `sixm-net::transport` + `quic`: trait, cap clamping, stream framing | M3 | M |
| 8 | `sixm-net::session` + `auth`: registry, exact-version admission, dev auth, 8-player cap | M3 | S |
| 9 | `sixm-net::handshake` and every rejection path with its message | M3 | M |
| 10 | `sixm-net::queue` plus `sixm-server` skeleton: tokio I/O thread, 30 Hz sim thread, `TimeSync` | M3 | M |
| 11 | `sixm-bot` bootstrap: `FakeGame`, connect, idle, position log | M3 | S |
| 12 | Non-loopback QUIC integration test, bot to server (M1 spike 6 confirmation) | M3 | S |
| 13 | `sixm-world::store` + `entity` + `grid`: SoA columns, generations, bucketed nearest-N, benches | M4 | M |
| 14 | `sixm-sync::ownership` + `validate`: claims, seats, limits, violations, freeze | M4 | M |
| 15 | `sixm-sync::interest`: selection, hysteresis, always-include rules, bucket filter | M4 | M |
| 16 | `sixm-sync::baseline` + `delta` + `snapshot`: ring, acks, records, striping, benches | M4 | M |
| 17 | `sixm-sync::interpolation`: buffer, clock, delay adaptation, extrapolation cap | M4 | M |
| 18 | `sixm-client-core::connect` + `session` + `entity`: state machine, table, spawn and despawn through game-api | M4 | M |
| 19 | `sixm-client-core::frame` + queues + echo reconciliation inside the 1 ms frame budget | M4 | M |
| 20 | Seats end to end: driver handover, passenger attach, seat offsets in build data | M4 | M |
| 21 | Join, leave, `EntityExit`, rejoin inside and outside the 30 s window | M4 | S |
| 22 | D1 exit-test harness: 2 real clients plus 6 bots at 100 ms RTT / 1 % loss, owner-versus-observer log diff | M4 | M |
| 23 | `sixm-sync::budget`: per-client accounting, ceiling enforcement, metrics | M9 | S |
| 24 | Step-up until a budget breaks: logic in `sixm-telemetry::loadtest`, `apps/bot/src/loadtest.rs` wires the connections; publish the curve | M9 | M |
| 25 | Transport decision point: keep `quinn` or replace it on the M9 numbers | M9 | S |
| 26 | Hot-path allocation removal, criterion regression gates in CI | M9 | M |
| 27 | Server-authoritative entity creation: config spawns (the D1 vehicles), model allowlist, per-bucket caps, `EntitySpawned` on interest entry, client create request default-deny ([M4-016](issues/M4-016-server-entity-creation-and-spawned-message.md)) | M4 | M |
| 28 | Environment replication: `Environment` control message, server clock/weather config, client apply through game-api ([M4-017](issues/M4-017-environment-clock-and-weather-replication.md)) | M4 | S |
| 29 | Netcode abuse hardening: QUIC address validation, half-open and per-IP caps, datagram/control rate buckets, future-tick and direction checks ([M4-018](issues/M4-018-netcode-abuse-limits.md)) | M4 | M |
| 30 | Resource-transfer wire classes (§4.2): `ResourceAdvertisement` pagination, `ResourceWantList`, per-file stream header with offset resume, `ResourceTransferFailed`; client caps enforced before allocation ([M6-027](issues/M6-027-resource-transfer-at-join-client-cache.md) consumes; serving side lands there) | M3/M6 | M |

### 6. Tests

The budget of every bench is in [benches/budgets.toml](../../benches/budgets.toml), which the CI gate
reads ([performance.md](performance.md#how-each-budget-is-measured)).

| Step | Unit | Integration | `sixm-bot` | Bench |
|---|---|---|---|---|
| 1 | generation wrap, free-list reuse, stale handle rejected | `World` spawn and despawn churn | — | — |
| 2 | every width 1–32, sign extension, truncated reads | fuzz: random bytes never panic | — | `bitbuf_roundtrip` |
| 3 | step, range and error bound per codec | property test: `decode(encode(x))` within half a step | — | `quantize_roundtrip` |
| 4 | version encode and decode, compatibility table | `Cargo.lock` matches `PINNED_BITCODE` | — | — |
| 5 | a 4.5 KiB `Hello`, all reject codes | mismatch rejected before any decode | — | — |
| 6 | record sizes equal §5.3–§5.4 bit for bit | decode of a hand-built golden datagram | — | `encode_ped_record`, `encode_vehicle_record`, `decode_record` |
| 7 | cap clamping, stream framing | loopback connect, 60 s of datagrams | — | `send_datagram_1k` |
| 8 | capacity cap, dev auth, token rejection | the ninth client rejected with `0x11` | 9 bots: 8 admitted, 1 rejected | — |
| 9 | every rejection path | all five reject codes observed | version-mismatch bot against a bumped server | — |
| 10 | queue full and empty, tick timing | 30 Hz over 10 000 ticks, drift under one tick | 8 bots idle for 10 min | `world_tick_empty` |
| 11 | fake game trait coverage | bot connects and appears to a second bot | idle then walk | — |
| 12 | — | non-loopback QUIC, 60 s, 0 drops at 1 % loss | this test is itself a bot run | — |
| 13 | generation reuse, grid insert, remove, nearest | nearest-N over 2 048 entities against brute force | — | `grid_nearest_64`, also with 4 096 entities |
| 14 | each check: speed, teleport, state change, silence | a violating bot is frozen and revoked | cheating-bot scenario | `validate_update` |
| 15 | always-include rules, hysteresis at the boundary | a client's set stable across 200 ticks | two bots crossing at 1 m | `interest_select_2048`, also crowded |
| 16 | ack window, ring eviction, full resend on a stale baseline | 1 % loss: no state older than 1.6 s | 8 bots, 1 % loss, 5 min | `snapshot_build_128` per tick |
| 17 | sampling between samples, extrapolation cap, delay adaptation | 100 ms RTT: no stall in the bot log | recorded trace replay | `interp_sample` |
| 18 | handle map, entity table | spawn and despawn inside 2 s | — | — |
| 19 | frame budget accounting | 1 ms per frame at 80 entities | D1 scenario, frame stats printed | `client_frame_80_entities` |
| 20 | seat state machine, all denials | driver handover, passenger attach, occupant derivation | both scenarios scripted | — |
| 21 | rejoin inside and outside the window | observers see the leave within 2 s | 20 rejoin cycles | — |
| 22 | log-format parser | error ≤ 0.5 m on foot, ≤ 2 m in a vehicle, join within 2 s | the exit test itself | — |
| 23 | budget arithmetic, ceiling behaviour | a client over its ceiling gets fewer records, never corrupt ones | 128 bots | — |
| 24 | step-up arithmetic | publishes players against tick time, bandwidth and RAM | the load test | — |
| 25 | — | the same scenarios on the replacement transport, if any | — | — |
| 26 | — | allocation counter is zero in every hot loop | 128 bots for 10 min | every bench above becomes a CI gate |
| 27 | cap and allowlist math, denied-create reasons | bot sees the seeded D1 vehicles; client create request denied by default | `vehicle_roundtrip` starts from a server-seeded car | — |
| 28 | `Environment` version monotonicity (stale replay is a no-op) | two bots agree on minute and weather after a server change | delayed heartbeat converges both clients | — |
| 29 | rate-bucket arithmetic at burst boundaries; future-tick and wrong-direction drops | flood bot is dropped and counted, tick stays in budget; seat-request spam denied | cheating-bot scenario extended with floods and replays | — |
| 30 | advertisement pagination under the 4 KiB frame cap; want-list and offset-resume bounds; over-cap advertisement refused before any stream opens | bot joins twice: first join transfers, second transfers zero bytes; truncated file resumes at `have` | transfer bot (§4.2, M6-027) | — |

Bench budgets derive from D15 ([ADR-0015](decisions/0015-performance-budgets.md)): the server encodes
≤ 205 k records/s at 128 players, so 100 ns per record is 2 % of a core; the client decodes 80 records
inside the 1 ms frame, so 60 ns is 5 % of it; selection at 5 Hz and sampling at frame rate stay under
0.5 % each. `performance.md` owns the totals; these are this subsystem's share. All are "initial, tune
in M9" and a regression fails review.

### 7. Spike dependencies

| Depends on | If the result is | Then change |
|---|---|---|
| M1 spike 6, QUIC from the DLL under larp | outbound QUIC blocked | `sixm-net` gains `relay.rs`, the launcher runs a relay, and §9's latency budget gains one hop; no other part changes |
| M1 spike 5, async create natives | spawn latency above 1.5 s, or a fiber is needed | the 2 s join budget moves to a placeholder actor until the real ped exists; a required fiber stays inside `sixm-gta6` ([ADR-0021](decisions/0021-tick-without-fibers.md)) and networking is unaffected |
| M2, game entity limits | the client renders fewer than 64 peds or 16 vehicles | lower `n_ped` and `n_vehicle` in build data; §10 bandwidth drops linearly; no code change |
| M2, speeds, door radius, seat offsets | different values | `SyncConfig` and build data only, never the wire layout |
| M2, remote entity set-position behaviour | the game jitters or ragdolls when a remote entity moves at 20 Hz | §9 gains native-side smoothing with a decaying offset; the buffer's contract is unchanged |
| M4, position-error measurement | error above the D1 threshold | first 30 Hz remote snapshots (§4), then one extra bit per ped axis (§5.5) |
| M9, transport measurement: measured, `quinn` is kept (§2) | `quinn` overhead dominates a budget | step 25 replaces the transport behind `sixm-net`; the wire format is transport-independent by design |
| M9, bandwidth at 128 | over budget | lower `n_ped`, then 15 Hz remote snapshots, then 11-bit ped offsets (§10.3) |
| M1-014 (discovery), then M2-022/M2-023, suppression and environment natives | a native set or frequency differs | build-data slots are filled with the measured names/ids; the wire (`Environment`, §7.6) does not change |
| M4, D1 run with server-seeded vehicles | a seeded vehicle is not visible within the join budget | the spawn path shares the §3 budget; a failure is a spawn-machine item (M2-012), not a wire change |

## Open questions

| # | Question | Answered by | What changes if the answer differs |
|---|---|---|---|
| 1 | Does the DLL's own QUIC reach a non-loopback server under larp, larp-amd and ReVictory? (`answers-A.md` Q1, R3) | M1 spike 6: yes on larp-amd and ReVictory, larp not measured (§2.3) | add the launcher relay and one hop of latency; the wire format stays |
| 2 | How many peds and vehicles can the client actually render, and does the number depend on distance or density? (R4) | M2 measurement, published as `n_ped` and `n_vehicle` in build data | lower N; bandwidth and server CPU drop; the interest algorithm is unchanged |
| 3 | Is the async spawn fast enough for the D1 2 s join budget, and does its latency grow with concurrent spawns? (R2) | M1 spike 5, M2 | a placeholder actor covers the gap, or the join budget is argued with M4 numbers |
| 4 | What are the real maximum speeds per movement state and per vehicle class in 1.0.2.1? | M2 measurement | `Limits` in `SyncConfig` changes; a wrong value causes false take-backs, not corruption |
| 5 | Does the game move a remote entity cleanly when its transform is written every tick, or does it need native smoothing? | M2, confirmed in M4 | the interpolation output gains a smoothing layer and the D1 error term moves into the game-side share |
| 6 | What jitter and loss do consumer links actually show, and does a 100 ms buffer hold at p99? | M4 with a simulated link, then M9 on the real internet | `interp_delay_ms` widens up to 250 ms, or the snapshot rate rises |
| 7 | Is 160 kbit/s downstream per client the right ceiling at 128 players? | M9 load test: yes, p99 is 94 kbit/s at 128 players and 112 with everybody at one spot ([scaling.md](scaling.md)) | lower N or the snapshot rate; §10.3 is recomputed |
| 8 | How is the server's TLS identity established: pinned self-signed certificate in the launcher, ACME, or a certificate issued by the central services? | `security.md` owner, needed by M3 step 7 | the handshake's transport step and the launcher's pin store change; `Hello` and everything above it do not |
| 9 | How much does one client's handle table churn, i.e. how often does a 4-bit generation wrap? | M4 with a busy scenario | either more handle bits (18/14 split) or forced full-state resends |
| 10 | Does the 30 Hz echo really help reconciliation, or does 20 Hz feel the same? | M4 rubber-banding measurement | the echo drops to 20 Hz, saving 0.4 KB/s upstream per client |
| 11 | How large is the GTA VI map, i.e. is ±41.9 km at 1 cm enough for absolute positions? | M2, world bounds from game data | one more bit per axis (24) for 83.9 km, or a two-level absolute encoding |
| 12 | Must developer-mode names be unique per server? (Join ticket format and lifetime: [services.md](services.md).) | M3 dev auth, M8 central services | dev mode gains a name reservation; nothing on the wire changes |
| 13 | Is `bitcode`'s output byte-stable across patch releases, or must the pin be exact down to the patch? | M3 step 4 test, re-checked on every `bitcode` upgrade | if unstable, control messages move to the hand-written encoder too |
| 14 | Is one simulation thread plus one tokio thread enough at 128 players, or does snapshot building need its own thread? | M9 measurement: enough, a tick takes 2.3 of its 33 ms at 128 players and 5 at 1 024 ([scaling.md](scaling.md)) | add a second snapshot thread sharded by client id; `WorldTick` already groups work per client |
| 15 | Resolved: one validation policy — the per-tick checks of §7.3 (ped sprint 8 m/s, vehicle 60 m/s initial), matching [security.md](security.md) §5.2; no 1 s-window check (12/90 m/s) exists in either document | tuning only: M2 speed measurement, then M4-004 on the D1 trace (see question 4) | `SyncConfig` limit values change; the mechanism does not |
| 16 | How does a server script move a server-created ped after spawn (a server update path), given v1 freezes server peds at their spawn transform? | M6 scripting design | a server-side `set_transform` host call feeding `World::apply` as owner `Server`; nothing on the client wire changes |
| 17 | What are the weather ids and clock natives on 1.0.2.1, and can weather be set by index? | M2-023 measurement | build-data `[weather]` and `[environment]` slots are filled; `Environment` wire fields do not change |
