# Server console skeleton with the `metrics` verbs

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-server, area/sixm-telemetry, type/feature
- Size: S
- Depends on: M0-008, M3-006
- Budget: none

## Context

A server with a fixed tick but no way to look inside it is untestable by hand: the M3 exit criterion
is a ten-minute run whose evidence is a tick histogram and a bandwidth figure, and the M4, M6 and M9
work all reaches the operator through the same console (D17 requires a server console; scripting.md
adds `ensure`, `restart`, `resmon` to it). This issue builds the skeleton and registers exactly the
three observability verbs; every later milestone adds commands to a console that already works.

Console ownership is settled and recorded: commands live in the console that owns them, the server
console of `sixm-server` registers `metrics` from `sixm-telemetry` and `resmon` from `sixm-scripting`
([ADR-0025](../decisions/0025-telemetry-crate.md),
[observability.md §5.4](../observability.md#54-export) item 3). `sixm-telemetry` owns the rendering —
table, watch, JSON line — because the same three formats are what the bot and the tests read.

## Scope

- `apps/server/src/main.rs`: start the console reader and register the verbs; no command logic (rule 6).
- `crates/core/telemetry/src/metrics/export.rs`: the console table renderer, the repeating `watch`
  view and the single-line JSON form (`export::log_line` from M0-008 is reused, not duplicated).
- The command surface itself: `metrics`, `metrics watch [seconds]`, `metrics json`, plus the usage
  line and the unknown-verb path.
- A read-only handle from the registry into the console so a command never blocks a producer.

## Out of scope

- `resmon` and every scripting command (M6); `ensure`, `restart`, `start`, `stop` (M6-004).
- Convar parsing and `server.cfg` (M6-010); this console reads no config file of its own.
- The in-game dev console and the dev overlay (M6-012, and the overlay is not before M7).
- A telnet or RCON-style remote console: not in the plan.
- Pushing metrics to any external sink.

## Acceptance criteria

- Against a running dev server, `metrics` prints the registry snapshot as a table with one row per
  metric and the p50/p95/p99 columns for histograms (observability tests row 11).
- `metrics watch 1` reprints once per second and stops on Enter without leaving the reader thread
  running; `metrics json` prints exactly one JSON object per invocation and it parses with a stock JSON
  parser in a test.
- An unknown verb prints the usage line and leaves the server running; an empty line is ignored.
- The console never blocks the tick: with `metrics watch 1` running, the tick p99 from M3-006's
  histogram stays within 5 % of the same run without the console (same assertion style as B5's
  overrun test).
- The registry handle is read-only at the console: a test asserts the snapshot is a copy and a mutation
  through the console cannot change a counter.
- Metric names printed by the console are the constants M0-008 registers, with no string literals in
  the console module (a rename is an API change, per observability tests row 2).
- `cargo test -p sixm-telemetry` and `cargo xtask layering` pass.

## Notes / references

- Open question for the plan owner: no module tree names the console's home. `apps/server/src/` is
  described in [services.md §1](../services.md#1-crates-and-modules) as `main.rs`, `config.rs`,
  `license.rs`, `admission.rs`, `listing.rs`, and [ADR-0025](../decisions/0025-telemetry-crate.md) says
  the console belongs to `sixm-server` without naming a file. Rule 6 of `00-context.md` §5.3 ("apps
  hold no logic") pushes the dispatch table into a crate, which suggests a small `console.rs` under
  `crates/core/telemetry/` with `apps/server/src/main.rs` only wiring stdin to it. This issue assumes
  the crate-side dispatch; the reviewer decides before implementation.
- `metrics` is the first verb, not the only one: the surface is a registry of `(name, help, closure)`,
  so M6 adds `resmon` without touching this issue's code.
