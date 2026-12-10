# `sixm-proto`: protocol version, limits and control messages

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-proto, type/feature
- Size: M
- Depends on: M0-003
- Budget: none

## Context

The wire has three independent version axes and no compatibility story between them:
[networking.md §11](../networking.md#11-protocol-version-and-compatibility) fixes `PROTOCOL = 0.1`,
ALPN `sixm/0.1`, `DEFAULT_PORT = 30210`, `PINNED_BITCODE` and `BUILD_DATA_SCHEMA = 1`, and admits a
client only on an exact match of all three ([ADR-0016](../decisions/0016-base-stack.md),
[ADR-0022](../decisions/0022-build-identity.md), D12). A hand-written bit-packed layout cannot be
made forward compatible without silent state corruption, so the decision has to happen before any
`bitcode` decode runs.

`Hello` is therefore a fixed-layout little-endian header and not `bitcode`
([networking.md §3](../networking.md#3-handshake-and-sessions)): magic `0x364D5849`, protocol,
bitcode, client semver, game build timestamp and hash, an optional 256-byte developer-mode name and
an optional 163-byte join ticket, ≤ 0.5 KiB, once per connection. `Welcome` and `Reject` are
`bitcode`, carry the server's rates and N (so retuning interest management stays a server-side
change) and the reject code plus the readable message the launcher shows. Two independent rejection
gates exist on purpose: ALPN fails at the TLS layer, `Hello` fails at the application layer with text.

## Scope

- `crates/core/proto/src/lib.rs`: crate doc (Owns / Must not / Depends on / Entry points), mod lines,
  re-exports.
- `crates/core/proto/src/error.rs`: one `Error` enum and `Result<T>`, following M0-003.
- `crates/core/proto/src/version.rs`: `PROTOCOL`, `alpn()`, `PINNED_BITCODE`, `check_compatible`.
- `crates/core/proto/src/limits.rs`: `MAX_DATAGRAM_PAYLOAD = 1152`, `TARGET_DATAGRAM_PAYLOAD = 640`,
  `MAX_RECORDS_PER_DATAGRAM` ([networking.md §2.2](../networking.md#22-datagram-payload-budget)),
  `MAX_CONTROL_FRAME = 4096` and `MAX_NAME_BYTES = 64` (the §2.4 control caps; a `PlayerJoined` name
  is a `String` on the wire and must be bounded before decode, not after).
- `crates/core/proto/src/control.rs`: `Hello`, `Welcome`, `Reject`, `ControlMessage`, `frame_control`,
  `read_control`; the fixed-layout `Hello` reader and the five reject codes `0x10`-`0x14`. Includes
  the entity-creation and environment variants `EntitySpawned`, `EntityCreateRequest`,
  `EntityCreateDenied`, `SpawnFailed` and `Environment`
  ([networking.md §7.6, §4.1](../networking.md#41-environment-clock-and-weather)); the direction
  allowlist of §7.8 is enforced by the receiver, not by the codec.
- `crates/core/proto/src/generated/`: the `bitcode`-derived control code, header "generated, do not
  edit", committed as required by `00-context.md` §5.3 rule 8.
- `Cargo.toml` (workspace): the `bitcode` pin as `= x.y.z` in `[workspace.dependencies]`, mirrored by
  the `PINNED_BITCODE` const.
- `crates/core/proto/tests/pinned_bitcode.rs`: reads `Cargo.lock` and compares it to `PINNED_BITCODE`.

## Out of scope

- The session registry and admission (M3-005) and the handshake state machine that calls
  `check_compatible` (M3-004).
- Ped, vehicle, update and echo datagram records (M3-016).
- `BUILD_DATA_SCHEMA` and the build data files themselves (`sixm-gta6`, M2-002); this issue only
  defines the constant the compatibility check compares.
- Any negotiation, downgrade or "compatible enough" decoder: rejected in
  [networking.md §11](../networking.md#11-protocol-version-and-compatibility).

## Acceptance criteria

- `cargo test -p sixm-proto --test pinned_bitcode` passes on the pinned tree and fails, naming both
  versions, when `Cargo.lock` is edited to a different `bitcode` patch (networking work order row 4).
- Unit test on `check_compatible`: equality on `PROTOCOL`, `bitcode` major.minor and
  `BUILD_DATA_SCHEMA` admits; one-minor bumps on each of the three axes reject with the matching
  code, and no combination of partial matches admits.
- Unit test: `Hello` with a 256-byte `dev_name` and a 163-byte `ticket` round-trips field for field;
  a `Hello` truncated by one byte and one with a bad magic both return `ProtoError` and never panic.
- Unit test: `EntitySpawned`, `EntityCreateRequest`, `EntityCreateDenied`, `SpawnFailed` and
  `Environment` round-trip field for field; a frame claiming a name over `MAX_NAME_BYTES` or a frame
  over `MAX_CONTROL_FRAME` is rejected at decode before allocation.
- Unit test: every reject code `0x10`-`0x14` round-trips, and the rendered message matches the
  template in [networking.md §11](../networking.md#11-protocol-version-and-compatibility) including
  both version pairs and the limit field.
- `cargo xtask layering` passes and `sixm-proto` depends on `sixm-common` only (rule 1 of
  `00-context.md` §5.4).
- `cargo clippy --workspace --all-targets -- -D warnings` is clean, and the `bitcode` pin is visible
  in one place in `Cargo.toml`.

## Notes / references

- This issue also answers open question 13 of [networking.md](../networking.md#open-questions): the
  pin test is the evidence for byte stability of `bitcode` output. The question is re-opened on every
  `bitcode` upgrade; if a patch release moves bytes, control messages move to the hand-written
  encoder and the protocol version bumps. Do not treat the test as closing it once.
- The `Hello` ticket field is filled by the launcher and verified by the server; the verification
  path lands in M3-019, while this issue only fixes the field's size and offset.
- Related: [services.md §3.1](../services.md#31-token-format) for the ticket size, and
  [ADR-0007](../decisions/0007-security.md) for the "rejection is loud" rule.
