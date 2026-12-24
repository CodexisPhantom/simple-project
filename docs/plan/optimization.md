# Optimization plan

**Done on 2026-12-24: all four waves are implemented, and the goal is reached.** The next section has the numbers. What
follows it is the plan as it was written, with its estimates, at the code of #421.

It comes from an analysis of the server, the network, the scripts on both sides and the client DLL. The launcher and the
central services were not looked at.

How sure a number is:

- **run**: from a load test of the real server.
- **test**: measured in a small program with our code or a copy of it, not in the real server.
- **estimate**: calculated from the two above.

All of it was measured on an Apple M3. **Nothing was measured on Linux, on Windows or in the game.** Size of a change: S is a
few places in one crate, M goes through several files or crates, L rebuilds a part. Paths are shortened: `net/src/quic.rs` is
`crates/core/net/src/quic.rs`, and `server` is `apps/server`.

## What came out

The load test of [next-steps.md](next-steps.md#what-one-server-carries), the code of #421 and that with all four waves in
turn on the same Apple M3 (run). The old one ran twice, the new one three times; the first run of the old one ended at 768
players, because two bots could not connect (#422).

| | Goal | #421 | Now |
|---|---|---|---|
| Tick p99 at 1,024 players | 16.6 ms | 25 ms | 7.5 ms |
| Tick mean at 1,024 players | | 10.7 ms | 5.0 ms |
| Longest tick of a run, while 128 join at once as well | 33 ms | 92 / 120 ms | 8.5 / 8.3 / 9.1 ms |
| Server memory at 1,024 players | 0.25 MiB each | 390 MiB, 0.38 each | 210 MiB, 0.21 each |
| Snapshots at 896 players | | 5.1 ms | 2.1 ms |
| Interest at 896 players | | 1.2 ms | 1.0 ms |
| Bytes per second and client at 1,024 players | | 11,100 | 6,900 |
| Server cores at 1,024 players | | 1.5 | 0.9 |

Single changes, each measured in its pull request:

- Packing a state once per tick (#434) made the snapshots 17 to 24% shorter, not the half it was meant to. The rest is
  the other changes, mostly #430, #433 and #435.
- With 3% loss 6 datagrams could not be read instead of 63,432, and 207 updates came late instead of 51,167 (#418).
- An event to 768 players takes 34 µs and 26 allocations instead of 444 µs and 6,153 (#436, test).
- 100 empty resources take 59 instead of 74 MiB (#440), and 80 entities that stand still 100 instead of 240 calls into the
  game per frame (#441, test).

**Not measured:** Linux, Windows, two machines, and anything in the game. To look at there: how 10 updates a second look
beyond 30 m (#435), and that a ped somebody pushed while it stands still is put back only after up to 7 frames (#441).

Not built, because the goal is reached without them: 5 Hz beyond 60 m, a lower rate behind the player, and what
[Only if the goal is not reached](#only-if-the-goal-is-not-reached) lists.

## Where we were

One server carries 768 players; the time per tick breaks first ([next-steps.md](next-steps.md#what-one-server-carries)).
At 896 players a tick takes 9 ms on average: 6.1 ms for snapshots, 1.3 for interest, 1.0 for receiving, 0.6 for the rest
(run). Memory is about 0.35 MiB for each player (run). Our part of the client takes 9 of 1,000 µs per frame with 80 entities
and about 1 MB (test), so the client needs little work before the first run in the game.

**Goal:** 1,024 players with a tick p99 of at most 16.6 ms on the same machine, no tick above 33 ms while 128 players join
at once, and about 0.25 MiB for each player.

**Decided by the owners:** entities that are far away get 10 updates a second instead of 20 (16). The protocol may change
wherever that makes it better, since nobody runs a server yet.

## Wave 1: bugs and stalls

They come first: each of them can be seen by players, or used by one hostile client.

| # | What | Why | Change | Size |
|---|---|---|---|---|
| 1 | **A join times out at random** (#422), `net/src/quic.rs:129` | quinn's default connection ids have only 2^24 values, and its answer to a new address takes one without looking whether it is in use. The packets of the new player then go to another connection. 5 of 18,000 connects failed, and 0 of 22,000 with 8 random bytes (test). The code of quinn confirms it. Our load runs failed somewhat more often than this explains, so repeat them after the fix. | An id generator with 8 random bytes | S |
| 2 | **Long ticks when many join or leave** (#425), `server/src/sim.rs:204`, `:251`, `sync/src/players.rs:117`, `:197` | Up to 64 join in one tick, everybody is told of each of them, and each message searches its receiver from the start. Ticks of 30 to 102 ms, in the seconds in which 128 bots joined (run). 256 leaving at once: 81 ms (test). | At most 8 joins per tick (240 a second; a player waits, nobody is refused). A table from client and from session to its place, for all lookups. Clean the messages once for all who leave. Give the memory of the burst back. Joins that wait are woken in order instead of asking every 5 ms. | M |
| 3 | **A script with 64 waiting coroutines stops answering** (#426), `scripting/src/sandbox.rs:143` | Every further event is dropped, runs a full garbage collection and writes an error. A tick of 117 ms (test). One player can cause it, and so can normal use with some hundred players. | No second collection in the same tick, its time counts for the script, the log is limited. The limit becomes a setting, with a higher default on the server (a waiting coroutine takes 1.9 KB). | S |
| 4 | **One lost datagram makes others freeze** (#418), `sync/src/replica.rs:139` | The client confirms a snapshot after any part of it. | Either each part says its number and whether it is the last, and the client confirms when all are there; or each datagram stands for itself and is confirmed alone. The issue compares both, also for 16. **Changes the protocol version.** | M |
| 5 | **Memory a stranger or a dead client can hold** (#427), `net/src/quic.rs:701`, `net/src/inbox.rs:65` | A client that stops answering holds up to 1 MiB: 402 MB for 767 of them (test). A connection that is not admitted yet may hold about 2.5 MB instead of the 8 KiB in the docs (read in the code). | Limits for what quinn may keep, 8 KB of datagrams to send. Give back inbox memory after a burst. | S |
| 6 | **Slow requests to `/info.json`** (#427), `server/src/info.rs:49` | The whole request is searched again after each read, so a stranger who sends single bytes makes it quadratic. | Search only what is new | S |
| 7 | **State bags** (#428), `scripting/src/state_bag.rs:142`, `:277`, `:325` | Empty ones are never removed on the client: after 4,096 no script can make another (test). A player who joins is told the state of the others, then nothing, then the state again. Writes of a client are limited by number, not by size. | Remove empty bags, tell once, count bytes | S |
| 8 | **Client** (#429), `client/src/entity.rs:263`, `client/src/session.rs:121`, `host/src/attach.rs:417` | A remote ped that the game removes never comes back. Nothing removes what was spawned after a disconnect. Jitter is measured per datagram, not per snapshot. The overlay of the spike is drawn unless it is turned off. | Fix each. The first two matter once the DLL runs the client frame; today it reads and drops what the server sends (`client/src/visit.rs:170`). | M |

## Wave 2: much gain for little work

| # | What | Gain | Change | Size |
|---|---|---|---|---|
| 9 | **Settings of the release build** (#430) | Snapshots and interest 15% faster, events 5 to 7%, the program 26% smaller, the build 30 s longer (test) | `lto = "fat"`, `codegen-units = 1`. `panic` stays `unwind` on the server. | S |
| 10 | **Wake a connection once per tick** (#431), not once per datagram, `net/src/queue.rs:93` | 28% fewer packets and system calls (test); about 9% of the CPU of the process (estimate) | Queue all of a tick, then wake | S |
| 11 | **Fewer network threads** (#431), `server/src/listen.rs:40` | 1.0 to 0.75 cores with #10 (test) | 2 by default instead of one per core, as a setting | S |
| 12 | **Bigger socket buffers** (#431), `net/src/quic.rs:684` | With the usual size on Linux 12,000 to 20,000 packets were lost while 2,000 joined, with 7.5 MB none (test) | Ask for more, log what was given, one line on `sysctl` in the guide | S |
| 13 | **Smaller queues per player** (#432), `server/src/link.rs:36` | About 80 MB of 290 at 768 players (estimate) | Control queue 512 to 128, since the backlog of #416 takes the rest. Box the one rare message that makes all of them 152 bytes instead of 64. Datagram queue with `Bytes` instead of 1,160 bytes per place. | M |
| 14 | **Small steps of the tick** (#433), `sync/src/players.rs:486`, `sync/src/baseline.rs:155`, `proto/src/bitbuf.rs:171`, `world/src/grid.rs:216` | About 0.5 ms of the 9 (estimate) | The echo stops at the last own entity. Vehicles are not looked for among the peds. The bit reader reads 8 bytes at once (6 times faster, test). One grid list per kind. | S |

Then measure again with the same runs, and put the numbers here.

## Wave 3: the big ones

| # | What | Gain | Change | Size |
|---|---|---|---|---|
| 15 | **Snapshots from packed state** (#434), `sync/src/snapshot.rs:103`, `players.rs:349` | 1.49 to 0.34 ms, 4 times faster, with the same bytes for 896 players (test); 6.1 to 2 or 3 ms in the server (estimate) | Read and pack each entity once per tick into one array, not once per receiver. Compare the packed values with the packed baseline. Write bits through a 64-bit register. Vehicles were not in the test. | L |
| 16 | **Fewer updates for who is far away** (#435) | 37 to 46% fewer records and 3.5 of 10 to 13 kB/s per client (test) | See below | M |
| 17 | **Pack a message to all players once** (#436), `server/src/sim.rs:372`, `scripting/src/state_bag.rs:212` | Nearly all of 781 allocations for one event to 768 players (test) | Queue the packed bytes behind an `Arc`, shared by all receivers. Messages to one player stay as they are. | M |
| 18 | **Handle table that grows** (#437), `proto/src/handle.rs:137` | 25 MB at 768 players (estimate) | Add places when they are needed, in the same order on both sides | M |
| 19 | **Fewer copies in script events** (#438), `scripting/src/events.rs:88`, `host.rs:431`, `export.rs:148` | 15 of 24 allocations per net event, about 7% of its time (estimate) | Names as `Arc<str>` from the schema, no copy of the payload per handler, fixed arrays for the 1 to 3 arguments | M |

### What a player is sent (16)

A player already gets only the nearest 64 peds and 16 vehicles within about 100 m. All of them come at the full rate, also
those far away or behind it. The steps, in order:

1. **10 Hz instead of 20** for who is farther than 30 m or not among the nearest 16. Everybody within 15 m keeps the full
   rate. The server compares with the newest confirmed snapshot that holds the same entities, so no record gets larger.
   Only the server changes.
2. **5 Hz** beyond 60 m. The client has to smooth over a longer time for these first.
3. **A lower rate behind the player**, if it is still needed. The client has to send the direction of the camera; today it
   sends that of the ped.

Nobody is left out, so nobody pops in when a player turns around. Not planned: hiding who is behind a wall, because the
server has no map of the game. How 10 Hz looks at 30 m can only be judged in the game, so the distances are settings.

## Wave 4: scripts and the client

| # | What | Gain | Change | Size |
|---|---|---|---|---|
| 20 | **The client starts scripts on the thread of the game** (#439), `client/src/script/packages.rs:101` | 113 ms in one frame for 50 medium resources, 2.2 ms for one of 64 KB (test); the limit is 1 ms | Read, check and compile on the task that fetches them. Start them within a time limit per frame. Scripts still cannot load bytecode themselves. | M |
| 21 | **Memory of a resource** (#440) | 14 of 74 MB with 100 resources (estimate) | One garbage collection after the start (18 µs). Then enforce the totals of [scripting.md](scripting.md), or correct them: about 43 idle resources already fill the 32 MiB of a client. | S |
| 22 | **Small ones for scripts** (#440), `server/src/reload.rs:16`, `scripting/src/sandbox.rs:92`, `scheduler.rs:308` | 10% of a core in developer mode with 100 resources (test); 32 of the 132 µs of a start (test) | Look for changed files every 500 ms instead of 50. Keep the guards compiled. Count timeouts instead of going through them. | S |
| 23 | **Fewer calls into the game** (#441), `client/src/entity.rs:266` | 240 calls per frame with 80 entities. Between 0.24 ms and 4.8 ms, for 1 or 20 µs per call; the real cost is unknown (estimate) | First measure one call in the game. Then leave out writes that change nothing, and repeat each now and then. | M |
| 24 | **Order and limits on the client** (#442), `client/src/entity.rs:248`, `client/src/queue.rs:246` | The four nearest appear first, not after up to 4 s (estimate); no frame of up to 16 ms after a stall (estimate) | Spawn the nearest first. A limit for messages per frame. | S |

## Only if the goal is not reached

- **Several threads for interest and snapshots.** 2 threads halve the time, 4 bring it to a third (test), and below about
  128 players it gets slower. Only after 15: that removes the work instead of spreading it.
- **A cheaper time limit for scripts**, 25 to 30% for scripts that calculate a lot (estimate). Needs unsafe code in a crate
  that forbids it.

## Looked at and left out

| Idea | Why not |
|---|---|
| `SmallVec`, `ArrayVec` | The running tick allocates nothing, so there is nothing to save. For messages and scripts a shared name, a plain array or no list at all does more (13, 17, 19), without larger messages. |
| SIMD by hand | Nothing left where it would pay. The compiler already does it in the interest step. The bit reader and writer gain more from whole words. |
| Another grid layout | Slower: 0.30 against 0.20 ms (test) |
| Structure of arrays for baselines and interpolation | Entries are used whole; interpolation is 0.1% of the frame |
| mimalloc | Measured and dropped ([ADR-0016](decisions/0016-base-stack.md)) |
| Machine code for Luau | Little gain with our time limit on, and none for calls to the host |
| One Lua state for all resources | Would save most of the memory, but goes against the isolation of [ADR-0005](decisions/0005-scripting.md) |
| A cache or SIMD for the pattern scan | 14 ms, once, on a thread of its own |
| Several sockets, `sendmmsg`, a build for newer CPUs | Not before a measurement on Linux |

## How each one is proven

- One issue and one pull request each. The bytes on the wire stay the same except for 4 and 16; 15, 17 and 18 have a test that
  compares old and new.
- The load test of [next-steps.md](next-steps.md#what-one-server-carries) before and after, three runs each, taking turns.
  Runs of about a minute.
- For 2, a new test: 128 join, then 256 leave, and the longest tick counts.
- 1, 5, 10, 11 and 12 rest on a small program. They count once the real server shows them, best on Linux.

## Order

Wave 1 first. Most of it can be done side by side: 1, 5, 6 and 12 in the network, 3 and 7 in the scripts, 8 in the client.
2 and 4 touch the same files as 15 and 16, so they are merged before those start. 9 is one line and can go in at any time,
but not between the two halves of a comparison.
