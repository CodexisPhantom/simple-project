# Scaling: how many players one server carries

**1 024 players in one server process on an Apple M3**, measured on 2026-12-24 with bots. The time of a tick breaks
first. It is the "after" column to [fivem-baseline.md](fivem-baseline.md), made with the method of
[performance.md](performance.md#m9-method-max-players-per-process).

Every row names the run it comes from, a `summary.json` in [scaling/](scaling/) as the load test wrote it. Times are
in ms. The percentiles are the bounds of histogram buckets, so 7.5 means "at most 7.5".

## Machine and scenario

| | |
|---|---|
| Machine | Apple M3, 8 cores, 16 GB, macOS. **Server and bots share it**, over loopback |
| Build | release; the code of `41da4b7`, and of `6738f3b` for the runs "before" |
| Players | bots on foot and in vehicles, spread over the map, in one routing bucket; 30 updates and 2 net events a second each |
| Movement | scripted (`load_step`). There are no recordings of players yet |
| Resources | the five of the load test (`apps/bot/load`), with timers and events |
| Interest | the 64 nearest peds and 16 nearest vehicles |
| Budgets | tick p99 16.6 ms (B5), 20 480 B/s per client at p99 (B6), 8 GB of memory |

```bash
cargo build --release -p sixm-server -p sixm-bot
target/release/sixm-bot --load-test target/release/sixm-server --out run --profile "my machine" \
  --start 640 --add 128 --bots 1024 --step 12s --settle 3s --break-after 60s
```

The other runs differ only in the players: `low` has `--start 128 --bots 512`, `more` has
`--start 1280 --add 256 --bots 1792`, `spot` has `--start 512 --add 256 --scenario load_spot`. The two `hold` runs have
one step of 40 s, because a step counts only when it stays under all budgets for 30 s.

## The curve

```mermaid
xychart-beta
  title "Tick time, mean (ms) against players"
  x-axis [128, 256, 512, 640, 768, 896, 1024, 1280, 1536, 1792]
  y-axis "ms" 0 --> 18
  line [2.3, 2.2, 3.2, 4.1, 3.8, 4.2, 5.0, 9.3, 11.9, 16.7]
```

The mean of the runs at each step, without `hold-1024`. From 1 280 on the bots take 3 to 4 of the 8 cores.

| Players | Run | Mean | p50 | p99 | Longest | Ticks over 16.6 ms | µs per player and tick | Scripts, mean | B/s per client, mean | p99 | Memory, MiB | Cores |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 128 | [low](scaling/low.json) | 2.3 | 3 | 4 | 4.3 | 0 | 18.0 | 0.19 | 8 000 | 11 724 | 40 | 0.3 |
| 256 | [low](scaling/low.json) | 2.2 | 3 | 4 | 4.3 | 0 | 8.7 | 0.15 | 6 800 | 12 000 | 64 | 0.3 |
| 384 | [low](scaling/low.json) | 2.2 | 3 | 4 | 13.1 | 0 | 5.7 | 0.13 | 6 200 | 10 000 | 89 | 0.4 |
| 512 | [low](scaling/low.json) | 3.2 | 4 | 10 | 24.8 | 1 | 6.3 | 0.16 | 6 100 | 10 000 | 114 | 0.5 |
| 640 | [new-1](scaling/new-1.json) | 4 | 4 | 6.4 | 6.4 | 0 | 6.2 | 0.17 | 9 800 | 14 000 | 137 | 0.6 |
| 640 | [new-2](scaling/new-2.json) | 4 | 4 | 6 | 6 | 0 | 6.2 | 0.17 | 10 100 | 14 000 | 137 | 0.6 |
| 640 | [new-3](scaling/new-3.json) | 4.2 | 5 | 7.1 | 7.1 | 0 | 6.5 | 0.18 | 9 900 | 14 000 | 137 | 0.6 |
| 768 | [new-1](scaling/new-1.json) | 3.8 | 4 | 5 | 5 | 0 | 4.9 | 0.19 | 7 300 | 10 000 | 161 | 0.7 |
| 768 | [new-2](scaling/new-2.json) | 3.8 | 4 | 5 | 6.9 | 0 | 4.9 | 0.19 | 7 400 | 12 000 | 161 | 0.7 |
| 768 | [new-3](scaling/new-3.json) | 3.9 | 4 | 5 | 7.2 | 0 | 5.0 | 0.19 | 7 300 | 12 000 | 161 | 0.7 |
| 896 | [new-1](scaling/new-1.json) | 4.2 | 5 | 7.5 | 7.5 | 0 | 4.7 | 0.22 | 6 900 | 10 000 | 184 | 0.8 |
| 896 | [new-2](scaling/new-2.json) | 4.2 | 5 | 7.5 | 7.5 | 0 | 4.6 | 0.21 | 6 900 | 10 000 | 184 | 0.8 |
| 896 | [new-3](scaling/new-3.json) | 4.2 | 5 | 5 | 7.5 | 0 | 4.6 | 0.22 | 6 900 | 10 000 | 185 | 0.8 |
| 1 024 | [new-1](scaling/new-1.json) | 5 | 5 | 7.5 | 7.5 | 0 | 4.9 | 0.26 | 6 900 | 10 000 | 210 | 0.9 |
| 1 024 | [new-2](scaling/new-2.json) | 5 | 5 | 7.5 | 8.3 | 0 | 4.8 | 0.25 | 6 900 | 10 000 | 210 | 0.9 |
| 1 024 | [new-3](scaling/new-3.json) | 4.9 | 5 | 7.5 | 7.5 | 0 | 4.8 | 0.25 | 6 800 | 10 000 | 211 | 0.9 |
| 1 024 | [hold-1024](scaling/hold-1024.json) | 5.8 | 7.5 | 10 | 12.5 | 0 | 5.7 | 0.28 | 7 800 | 14 000 | 215 | 1.0 |
| 1 280 | [more-1](scaling/more-1.json) | 10.3 | 10 | **25** | 54.4 | 7 | 8.0 | 0.42 | 9 400 | 14 000 | 280 | 1.4 |
| 1 280 | [more-2](scaling/more-2.json) | 8.7 | 10 | 15 | 15 | 0 | 6.8 | 0.37 | 9 900 | 14 000 | 269 | 1.4 |
| 1 280 | [hold-1280](scaling/hold-1280.json) | 8.8 | 10 | **25** | 62.3 | 13 | 6.9 | 0.43 | 6 900 | 14 000 | 283 | 1.3 |
| 1 536 | [more-1](scaling/more-1.json) | 10.6 | 12.5 | **25** | 25 | 12 | 6.9 | 0.51 | 5 800 | 12 000 | 336 | 1.7 |
| 1 536 | [more-2](scaling/more-2.json) | 13.1 | 15 | **22.8** | 22.8 | 26 | 8.6 | 0.75 | 7 500 | 12 000 | 344 | 1.8 |
| 1 792 | [more-1](scaling/more-1.json) | 17.1 | 25 | **25** | 25 | 215 | 9.5 | 1.01 | 5 800 | 12 000 | 404 | 2.1 |
| 1 792 | [more-2](scaling/more-2.json) | 16.4 | 16.6 | **25** | 25 | 192 | 9.2 | 1.02 | 6 500 | 12 000 | 398 | 2.0 |

- **The last step under all budgets is 1 024 players.** It held for 40 s, with a p99 of 10 ms and no tick over 16.6 ms.
- **At 1 280 the tick breaks (B5)**, in two of three runs. All bots got in and stayed, up to 1 792.
- Bandwidth (B6) never broke: a client gets less than 14 000 B/s at p99, because it is told about the same number of
  neighbours however many players there are. Records were left out of snapshots only in `more-2` with 1 792 players.
- Memory never came near its limit: 0.21 MiB for each player.
- 1 024 bots send 68 events a tick together. With the five resources that is 0.26 ms of the 4 ms that scripts may take.

With everybody at one spot, the worst case for bandwidth:

| Players | Run | Mean | p50 | p99 | Longest | Ticks over 16.6 ms | µs per player and tick | Scripts, mean | B/s per client, mean | p99 | Memory, MiB | Cores |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 512 | [spot](scaling/spot.json) | 3.6 | 4 | 5 | 7.5 | 0 | 7.1 | 0.17 | 12 000 | 14 000 | 112 | 0.6 |
| 768 | [spot](scaling/spot.json) | 4.4 | 5 | 7.5 | 7.5 | 0 | 5.7 | 0.18 | 12 300 | 14 000 | 162 | 0.7 |
| 1 024 | [spot](scaling/spot.json) | 6.1 | 7.5 | 10 | 10 | 0 | 6.0 | 0.26 | 11 800 | 14 000 | 213 | 0.9 |

## The three top costs, before and after

The means of three runs each at 896 players, where the server broke before: `before-1` to `before-3` with the code
before the first fix (#420), and `new-1` to `new-3`.

| Step of the tick | Before | Now | |
|---|---|---|---|
| 1. Snapshots: delta, encoding, budget | 9.01 ms | 2.10 ms | -77% |
| 2. Interest: what each client is told about | 2.60 ms | 1.03 ms | -60% |
| 3. Receiving: reading and checking what clients sent | 1.00 ms | 0.61 ms | -39% |
| Scripts of all resources | 0.35 ms | 0.29 ms | -18% |
| Messages of the control streams | 0.31 ms | 0.11 ms | -63% |
| **Whole tick** | 13.35 ms | 4.18 ms | -69% |

At 896 players the p99 of the three runs went from 25, 86 and 25 ms to 7.5, 7.5 and 5. The first two costs fell by more than half. Receiving did
not, but the budget that broke at this step does not break any more, and the limit went from 768 to 1 024 players.
[optimization.md](optimization.md) says what was changed.

<details>
<summary>The runs before the fixes</summary>

These had their ceilings switched off, so that all steps ran.

| Players | Run | Mean | p50 | p99 | Longest | Ticks over 16.6 ms | µs per player and tick | Scripts, mean | B/s per client, mean | p99 | Memory, MiB | Cores |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 512 | [before-1](scaling/before-1.json) | 7 | 7.5 | 10 | 12.5 | 0 | 13.7 | 0.14 | 12 900 | 16 000 | 195 | 0.9 |
| 512 | [before-2](scaling/before-2.json) | 6.9 | 7.5 | 10 | 12.5 | 0 | 13.5 | 0.14 | 13 000 | 16 000 | 194 | 0.9 |
| 512 | [before-3](scaling/before-3.json) | 7.3 | 7.5 | 10 | 12.5 | 0 | 14.3 | 0.14 | 13 000 | 16 000 | 196 | 1.0 |
| 640 | [before-1](scaling/before-1.json) | 7.5 | 7.5 | 12.5 | 16.6 | 0 | 11.8 | 0.16 | 11 600 | 18 000 | 246 | 1.0 |
| 640 | [before-2](scaling/before-2.json) | 7.6 | 7.5 | 12.5 | 50.9 | 2 | 11.8 | 0.16 | 11 500 | 18 000 | 247 | 1.0 |
| 640 | [before-3](scaling/before-3.json) | 7.3 | 7.5 | 12.5 | 12.5 | 0 | 11.4 | 0.16 | 11 500 | 18 000 | 244 | 1.0 |
| 768 | [before-1](scaling/before-1.json) | 9 | 10 | 15 | 25 | 1 | 11.8 | 0.19 | 11 100 | 16 000 | 291 | 1.2 |
| 768 | [before-2](scaling/before-2.json) | 9.1 | 10 | 15 | 25 | 1 | 11.8 | 0.19 | 10 800 | 16 000 | 289 | 1.2 |
| 768 | [before-3](scaling/before-3.json) | 9.1 | 10 | 15 | 25 | 2 | 11.9 | 0.19 | 10 900 | 16 000 | 287 | 1.2 |
| 896 | [before-1](scaling/before-1.json) | 12.4 | 12.5 | **25** | 33.3 | 29 | 13.9 | 0.24 | 11 200 | 18 000 | 333 | 1.4 |
| 896 | [before-2](scaling/before-2.json) | 14.9 | 15 | **85.9** | 85.9 | 89 | 16.6 | 0.27 | 10 800 | 16 000 | 340 | 1.4 |
| 896 | [before-3](scaling/before-3.json) | 12.7 | 12.5 | **25** | 33.3 | 48 | 14.2 | 0.23 | 11 000 | 16 000 | 338 | 1.4 |

</details>

What costs most now, at 1 024 players (`new-1` to `new-3`). A next round starts here:

| Step | Mean | Share |
|---|---|---|
| Snapshots (`sixm_sync::players::Players::send`) | 2.48 ms | 50% |
| Interest (`sixm_sync::interest`, `sixm_world::SpatialGrid`) | 1.25 ms | 25% |
| Receiving (`Simulation::receive` in `apps/server/src/sim.rs`) | 0.72 ms | 15% |

## Next to FiveM

No row of [fivem-baseline.md](fivem-baseline.md) got a measured value for FiveM. More than 48 slots there need a paid
tier, and FiveM has no bots, so the same scenario cannot be run on it. What can be put side by side are its published
limits, on other machines and in another game:

| | FiveM, published | SixM, measured here |
|---|---|---|
| Players in one process | 2 048 is the limit of the setting; about 600 in the largest load test Cfx.re reported (2020); "1000+" in production, without figures | 1 024 bots |
| Ticks per second of the synchronization | 60 by default | 30, and snapshots 20 times a second |
| CPU, memory and bandwidth per player | not published | 4.9 µs per tick, 0.21 MiB, 6 900 B/s |

This does not say which of the two is faster.

## What these numbers do not say

- **Real players.** Bots walk a script, and their client costs no frame time. How the game copes with 64 peds is an open
  question of M2.
- **Two machines, Linux, Windows, a real network.** Nothing of that was measured.
- **Hours.** The longest step took 40 s.

Marks of the plan that these runs did not settle, and what will:

| Mark | Decided by |
|---|---|
| `n_ped` and `n_vehicle` (networking.md §8) | the limits of the game, M2 |
| `TARGET_DATAGRAM_PAYLOAD`, the ring of 32 baselines (networking.md §2.2, §5) | links with loss and delay, M4 |
| Rate of a net event, size of a state bag, 64 refused events in 60 s (scripting.md §10, security.md §5) | the resources of real servers, after M8 |
