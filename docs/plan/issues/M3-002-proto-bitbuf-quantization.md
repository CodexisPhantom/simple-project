# `sixm-proto`: bit writer/reader and quantization primitives

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-proto, type/feature
- Size: M
- Depends on: M0-004, M3-001
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (per-client bytes as sized in networking.md §10), B8 (0 allocations per tick in steady state)

## Context

Every byte on the datagram path is hand-written and bit-packed: no serde, no reflection, no
allocation, encoders write into a preallocated per-client scratch buffer
([networking.md §5](../networking.md#5-wire-format-and-quantization), D15, D16). The two primitives
below decide the size of every record and therefore B6, and they run once per field per record on the
server tick, so their cost lands inside B5.

The ranges are not free parameters: they are derived against the D1 error thresholds in
[networking.md §5.5](../networking.md#55-quantization-against-the-d1-thresholds) — a 12-bit relative
ped offset is 7.8125 mm over ±16 m because a sprinting ped moves 8.4 m in one round trip plus one
snapshot interval, and a 14-bit vehicle offset is 31.25 mm over ±256 m against 40 m/s. Changing a bit
count changes B6 linearly and must re-derive §5.5 in the same review.

## Scope

- `crates/core/proto/src/bitbuf.rs`: `BitWriter`, `BitReader`, unsigned widths 1-32 and two's
  complement signed values, LSB-first within a byte (arbitrary but fixed once, §5.1).
- `crates/core/proto/src/quant.rs`: `CoordCodec`, `AngleCodec`, `VelocityCodec`, `MovementState`; a
  signed position offset quantized against a codec that fixes bits and range, angles over the full
  `2π` circle with wrap, velocities symmetric around zero.
- `crates/core/proto/benches/bitbuf.rs` and `crates/core/proto/benches/quant.rs`.
- A fuzz target over random bytes fed to `BitReader`, per the fuzz layout of
  [security.md §1](../security.md#1-crates-and-modules) (own workspace, nightly, CI job only).

## Out of scope

- Ped and vehicle records, update and echo headers (M3-016) — they consume these primitives.
- `handle.rs` and the per-client handle table (M3-015).
- Snapshot building, delta selection and interest management (M4).

## Acceptance criteria

- `cargo test -p sixm-proto bitbuf` covers every width 1-32, sign extension of the most negative
  value, reading past the end of a buffer, and a writer/reader pair that stops mid-byte.
- Property test `decode(encode(x))` is within half a step for every codec, including the wrap cases
  of `AngleCodec` at `0` and `2π-` (networking tests row 3).
- Fuzz: 60 s per pull request and 300 s weekly of random bytes into `BitReader` and into each decoder produce no panic and no
  out-of-bounds read.
- `cargo bench -p sixm-proto --bench bitbuf` reports `bitbuf_roundtrip` at or below 10 ns;
  `cargo bench -p sixm-proto --bench quant` reports `quantize_roundtrip` at or below 10 ns. The CI
  bench gate from M0-004 fails the job on a regression over 10 percent.
- A counting-allocator test asserts zero allocations for encoding and decoding one value of each
  codec into a caller-provided buffer (B8).
- The bit counts asserted in tests are the ones in
  [networking.md §5.3](../networking.md#53-ped-record)-[§5.4](../networking.md#54-vehicle-record):
  a 12-bit relative ped axis, a 23-bit absolute ped axis, 12-bit yaw, 5-bit movement, 6-bit speed and
  the vehicle's 14-bit relative axis, 10-bit rotation and 10-bit velocity.

## Notes / references

- The codec bit counts are shared with M3-016 and with `sixm-sync`'s snapshot sizing in M4; a change
  here is a wire change and a protocol version bump.
- The fuzz crate is a separate workspace because `cargo-fuzz` needs nightly while the project
  toolchain is pinned stable (see the fuzz row of [security.md §6](../security.md#6-tests)).
- Open question for the reviewer, not blocking: whether the fuzz target for the bit reader lives in
  `sixm-proto/fuzz` or in the security crate's fuzz workspace. The plan lists fuzz targets only for
  security (steps 3 and 5), while networking work order row 2 asks for "one fuzz target" here.
