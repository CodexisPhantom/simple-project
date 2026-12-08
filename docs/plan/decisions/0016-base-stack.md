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

## Alternatives rejected
- ENet/laminar/renet: no built-in encryption or congestion control equal to QUIC.
- serde_json/bincode for control messages: larger or not stable across versions.
- Simulation inside tokio tasks: non-deterministic tick timing.
