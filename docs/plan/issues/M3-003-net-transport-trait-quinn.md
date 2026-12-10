# `sixm-net`: transport trait and quinn implementation

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, type/feature
- Size: M
- Depends on: M0-004, M3-001
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

One QUIC connection per client through `quinn`, ALPN `sixm/0.1` (D16,
[ADR-0016](../decisions/0016-base-stack.md)), behind a `Transport` trait so the M9 transport decision
(work order row 25) can replace the implementation without touching `sixm-proto`, `sixm-sync` or
`sixm-world`. `quic.rs` is the only module allowed to name `quinn` types, which is what makes the
replacement seam real rather than nominal.

Two channels, not more ([networking.md §2.1](../networking.md#21-what-goes-where)): unreliable QUIC
datagrams for snapshots, echoes and state updates, one reliable bidirectional stream for control
messages. The payload cap is arithmetic, not a guess: 1280 B minimum IPv6 MTU minus headers gives
1200 B of our payload, `MAX_DATAGRAM_PAYLOAD = 1152` with 48 B held back, clamped at runtime to
`quinn`'s negotiated `max_datagram_size()`, and `TARGET_DATAGRAM_PAYLOAD = 640` so a full snapshot
can be split across datagrams sharing one header and one baseline
([networking.md §2.2](../networking.md#22-datagram-payload-budget)).

## Scope

- `crates/core/net/src/lib.rs`: crate doc, mod lines, re-exports.
- `crates/core/net/src/error.rs`: `NetError`, `Result<T>`.
- `crates/core/net/src/config.rs`: `NetConfig` (port, ALPN, datagram caps, connection limits).
- QUIC server limits per [networking.md §2.4](../networking.md#24-transport-abuse-limits): address
  validation (Retry) enabled, the anti-amplification budget honoured before validation, at most one
  control stream plus stream 0 per connection (`max_concurrent_bidi_streams` small and fixed), a
  connection idle timeout, and the half-open stub cap `2 x capacity + 16` with at most 8 stubs per
  source IP enforced at accept time (the registry half is M3-005).
- `crates/core/net/src/transport.rs`: `Transport`, `ConnectionLike`, `Listener` — the replacement
  seam.
- `crates/core/net/src/quic.rs`: `QuinnTransport`, `QuinnConnection`, certificate wiring hook (the
  verifier itself arrives with M3-018).
- `crates/core/net/src/datagram.rs`: send and receive with the payload cap, no allocation on receive.
- `crates/core/net/src/stream.rs`: the reliable length-prefixed channel.
- `crates/core/proto/src/limits.rs` is consumed, not modified: the caps live there (M3-001).
- `crates/core/net/benches/datagram.rs`; integration test `crates/core/net/tests/loopback.rs`.

## Out of scope

- Handshake state machine and rejection paths (M3-004); session registry (M3-005).
- Certificate fingerprint verification and the pin store (M3-018).
- The loopback relay of `sixm-net/src/relay.rs`, built only if M1-006 fails
  ([networking.md §2.3](../networking.md#23-the-dlls-own-network-q1)); no ADR, no relay work here.
- Recording and replay (`crates/core/net/src/record*`, M3-014 and M3-020).

## Acceptance criteria

- Unit test: `MAX_DATAGRAM_PAYLOAD` is clamped to the peer's negotiated `max_datagram_size()`, and a
  send larger than the clamped cap is refused before it reaches `quinn`.
- Unit test: the stream channel frames messages with a length prefix and reassembles split reads,
  including a zero-length message and a message at the configured maximum.
- Integration `crates/core/net/tests/loopback.rs`: a loopback client and server exchange 60 s of
  datagrams at `TARGET_DATAGRAM_PAYLOAD` with no error, and a peer opening a connection with a
  different ALPN string is refused at the TLS layer.
- `cargo bench -p sixm-net --bench datagram` reports `send_datagram_1k` at or below 400 ns; the
  receive path is allocation-free, asserted by a counting-allocator test (B8).
- Integration: a raw peer that opens a connection past the half-open cap (8 stubs from one address)
  is refused at accept time with no session allocated; a peer that sends nothing after connect holds
  a stub only until the handshake timeout (M3-004) and frees it.
- No `quinn` type escapes the module: `grep -rn "quinn::" crates/core apps` returns hits only in
  `crates/core/net/src/quic.rs` and `Cargo.toml` files.
- `cargo xtask layering` passes; `sixm-net` depends on `sixm-common` and `sixm-proto` only.

## Notes / references

- Socket binding follows the gotcha in [research/third-party.md](../research/third-party.md#network-sandbox-r3):
  an explicit `0.0.0.0:0` or `[::]:0` of the server's address family, never a wildcard dual-stack
  bind. The larp sandbox narrows a wildcard `bind` to loopback, and that narrowing is exactly what
  would break the client DLL.
- M1-006 (outbound QUIC from the DLL under each layer) can still fail; this issue must not assume its
  result. The relay fallback is a separate issue gated on an ADR.
- The M9 transport decision re-reads this issue's seam: if `quinn` overhead dominates a budget, only
  `quic.rs` is replaced ([networking.md §7](../networking.md#7-spike-dependencies), row 25).
