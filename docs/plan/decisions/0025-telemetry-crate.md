# ADR-0025: Metrics, crash records and position logs in `sixm-telemetry`

## Status
Accepted

## Context
`00-context.md` §5.2 limits `sixm-common` to logging setup, config loading and shared ids. The
metrics registry, crash record, position log and log paths are used by every binary and by `xtask`
([observability.md](../observability.md)).

## Decision
Add the core crate `sixm-telemetry` at `crates/core/telemetry/` (M0), below `sixm-common`'s
consumers and depending on nothing else in the workspace. Logging setup stays in `sixm-common`.
Console commands live in the console that owns them: the server console of `sixm-server`
(see [scripting.md](../scripting.md)) registers `metrics` from `sixm-telemetry` and `resmon` from
`sixm-scripting`.

## Consequences
- The crate map gains one row; the layering check needs no change.

## Alternatives rejected
- Grow `sixm-common`: breaks its "nothing else" charter and becomes a junk drawer (rule 3).
- `metrics`/`prometheus` crates: heavier than a handful of atomics and histograms for D15 hot paths.
