# Determinism digest and `cargo xtask lints`

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/xtask, area/ci, type/test
- Size: S
- Depends on: M3-020, M0-007
- Budget: none

## Context

A replay that "looks the same" is not evidence. The check is mechanical: hash the world state every 30
ticks and compare the file with a stored golden digest, so a behaviour change shows up as a different
digest at a named tick rather than as a screenshot
([observability.md §7.5](../observability.md#75-replay-and-determinism)). The hash is FNV-1a over
entity index, generation, position, heading and velocity, in sorted index order — sorted, because
unordered iteration in state a snapshot depends on is the second determinism prohibition, and the hash
is where it gets caught.

The other half is the rule that makes `VirtualClock` meaningful: no wall clock below the apps. A grep is
crude and exactly right here — one `Instant::now` added to `crates/core/net` silently breaks replay
determinism, and no test catches it, because the test would have to be a replay of the test.

## Scope

- `xtask/src/lints.rs`: the grep of `crates/` for `Instant::now`, `SystemTime::now` and
  `SystemTime::elapsed` outside `sixm-telemetry`, with a documented allow-list, failing CI with the
  offending path and line.
- `xtask/src/main.rs`: dispatch for the `lints` verb, documented in the usage text next to `layering`.
- `xtask/Cargo.toml`: the path dependency on `sixm-telemetry` that makes the comparison command possible
  later (per [observability.md §P1](../observability.md#p1-crates-and-modules)).
- The digest function itself, FNV-1a over the documented field list, with the digest file format (one
  line per digest: tick, hash) — placed with the replay driver, since only the driver owns world state
  ([observability.md §7.5](../observability.md#75-replay-and-determinism)); M3-022 wires it to a
  command line.
- `.github/workflows/ci.yml`: the `lints` job, and the golden digest file for the committed recording
  with the two-replay comparison.

## Out of scope

- The `--record` and `--replay` command-line drivers (M3-022) and `ReplayTransport` itself (M3-020).
- A seeded RNG on the replay path: there is none in M3, and when M4 adds one its seed goes in a `probe`
  record.
- `cargo xtask exit-test` and the D1 thresholds (M4-013).
- Widening the lint to `apps/`: apps are allowed a wall clock.

## Acceptance criteria

- `cargo xtask lints` exits 0 on the tree and exits non-zero when an `Instant::now` is added to
  `crates/core/net`, naming the file and line (observability tests row 17). The temporary edit is not
  committed and the transcript is attached to the pull request.
- The lint's allow-list names `sixm-telemetry` only; adding a second entry needs a comment in the source
  explaining why, and the test that parses the allow-list fails if an entry has no comment.
- The digest of a fixed world snapshot equals a committed constant, and changing one entity's heading by
  one bit changes it.
- Two replays of the committed recording produce the same digest file; CI fails when the file differs
  from the stored golden copy and prints the first differing tick and entity.
- The digest is order-stable: a test shuffles entity insertion order and asserts the digest is
  unchanged, which is the mechanical form of "no unordered iteration".
- `cargo test -p sixm-net` and `cargo xtask layering` pass, and the `lints` job is green on a pull
  request that does not touch time handling.

## Notes / references

- The digest and the drivers share `apps/bot/src/replay.rs` in the plan's tree. Sequence them: this issue
  lands the digest with a test-only caller and M3-022 wires the flags; a reviewer should see two small
  diffs, not one large one. If the reviewer prefers, the digest moves into a small module of its own
  under `apps/bot/src/`, which the plan does not name — the same open question as M3-009's module path.
- FNV-1a is chosen for cost, not for strength: it runs inside the driver, on replay, and its job is to
  be sensitive to a changed byte, not to resist an attacker.
