# ADR-0016: Base stack and transport

## Status
Accepted

## Context
Source: `docs/bootstrap/00-context.md` D16.

## Decision
`tracing` for logs; TOML config; `thiserror` in libraries, `anyhow` only in binaries. Server I/O
on tokio; simulation on its own thread, never in async tasks. Transport: QUIC through `quinn`
(unreliable datagrams for snapshots, streams for reliable messages), behind the `sixm-net`
interface. Wire format: hand-written quantized bit-packed snapshots and deltas; control messages
in `bitcode` with the exact version pinned and tied to the protocol version. Client threads talk
through lock-free SPSC queues. Server allocator: mimalloc, kept only if a benchmark shows a gain.

## Consequences
- Outbound QUIC from the DLL under larp must be verified (R3, M1 spike 6).
- A `bitcode` upgrade is a protocol version bump ([networking.md](../networking.md)).
- The transport stays `quinn`: measured in M9, it takes no part of the tick ([networking.md §2](../networking.md#2-transport)).
- The server keeps the allocator of the system: mimalloc showed no gain ([below](#amendment-mimalloc-is-dropped-2026-12-24)).

## Amendment: mimalloc is dropped (2026-12-24)

The rule, fixed before the first run: keep mimalloc only if the tick p99 or the tick mean gets at least 5% better, or
RSS falls by at least 5%, at the highest number of players that both builds carry (tick p99 <= 16.6 ms), by more than
equal runs differ among themselves.

Measured with `mimalloc` 3.7.3 as the global allocator of `sixm-server` (crate and C code are MIT), on an Apple M3
(8 cores, 16 GB, macOS), server and bots on the same machine over loopback, with `sixm-bot --load-test`. The two builds
ran in turn. Every run is listed, in ms and MiB.

| players | allocator | tick mean | tick p50 | tick p99 | server RSS |
|---|---|---|---|---|---|
| 8 | system | 0.30, 0.34, 0.33 | 0.50, 0.50, 0.50 | 1.00, 1.00, 1.00 | 21, 21, 21 |
| 8 | mimalloc | 0.24, 0.29, 0.18 | 0.25, 0.50, 0.25 | 2.00, 0.87, 1.18 | 26, 26, 26 |
| 32 | system | 0.46, 0.84, 1.10 | 0.50, 1.00, 2.00 | 2.00, 4.00, 2.00 | 29, 29, 29 |
| 32 | mimalloc | 0.95, 1.05, 0.57 | 2.00, 2.00, 0.50 | 3.00, 2.95, 2.00 | 34, 35, 35 |
| 64 | system | 1.10, 0.85, 1.57 | 1.00, 1.00, 2.00 | 3.00, 3.00, 4.00 | 37, 40, 41 |
| 64 | mimalloc | 1.80, 1.98, 1.98 | 2.00, 3.00, 3.00 | 5.00, 4.00, 3.59 | 45, 45, 45 |
| 128 | system | 1.98, 2.29, 1.63 | 2.00, 3.00, 2.00 | 5.00, 5.00, 3.00 | 59, 62, 62 |
| 128 | mimalloc | 2.36, 2.06, 2.33 | 3.00, 2.00, 3.00 | 4.00, 4.00, 7.50 | 66, 67, 66 |
| 256 | system | 4.75, 4.42, 3.99 | 5.0, 5.0, 5.0 | 6.6, 7.5, 6.6 | 106, 108, 106 |
| 256 | mimalloc | 4.39, 4.15, 3.67 | 5.0, 5.0, 4.0 | 7.5, 7.5, 7.5 | 114, 112, 111 |
| 512 | system | 6.23, 6.71, 6.44 | 7.5, 7.5, 7.5 | 10.0, 12.5, 12.5 | 196, 195, 196 |
| 512 | mimalloc | 6.17, 6.56, 6.33 | 7.5, 7.5, 7.5 | 10.0, 10.0, 12.5 | 206, 202, 198 |
| 768 | system | 10.8, 13.5, 17.8 | 12.5, 12.5, 16.6 | 33.3, 33.3, 120 | 294, 293, 285 |
| 768 | mimalloc | 11.1, 10.6, 11.1 | 12.5, 10.0, 12.5 | 25.0, 33.3, 25.0 | 303, 299, 295 |
| 768, again | system | 11.5, 11.0, 11.2, 11.1 | 12.5, 12.5, 12.5, 12.5 | 25, 25, 25, 25 | 302, 294, 291, 294 |
| 768, again | mimalloc | 11.8, 11.2, 11.4 | 12.5, 12.5, 12.5 | 25, 25, 25 | 296, 303, 311 |

- Both builds carry 512 players, neither 768. At 512 the mean of the runs is 1.7% lower with mimalloc (equal runs
  differ by up to 7%), the p99 is in the same buckets and RSS is 3% higher. At 128 and below RSS is 9 to 24% higher.
- The first 768 runs with the system allocator differ by 7 ms among themselves. The machine was busy, so 768 was run
  again: the means differ by 2%, in favour of the system allocator. A fourth mimalloc run of this set has no figures,
  because one of its 768 bots timed out while joining.
- The criterion benches, three runs each in turn: `world_tick_empty` 1.01 ns with both; `snapshot_build_128` 824, 825
  and 903 µs with the system allocator, 819, 821 and 829 µs with mimalloc (budget 1.5 ms).

Decision: dropped. No dependency and no feature flag are in the tree. A new measurement is worth it only if the tick
starts to allocate, or if a Linux host shows a problem with glibc's allocator: Linux was not measured.

## Alternatives rejected
- ENet/laminar/renet: no built-in encryption or congestion control equal to QUIC.
- serde_json/bincode for control messages: larger or not stable across versions.
- Simulation inside tokio tasks: non-deterministic tick timing.
