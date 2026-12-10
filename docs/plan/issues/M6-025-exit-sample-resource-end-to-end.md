# Exit: sample resource end to end, server and in game

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/bot, type/test, status/provisional
- Size: M
- Depends on: M6-007, M6-008, M6-009, M6-010, M6-011, M6-012, M6-013, M6-014, M6-027, M6-028, M6-029
- Budget: B1 (<= 1 ms per frame)

## Context

The M6 exit criterion in [milestones.md](../milestones.md#m6--scripting-v1) is one end-to-end run of the
language and the machinery, not a list of green units: a sample resource with server and client scripts, net
events with schemas, an export, a command, a state bag and a timer runs on the server and in game; hot
reload works; a schema violation and a CPU overrun are reported with `resource:file:line`; profiler output
is exported; the client script cost stays inside B1. No other M6 issue owns that sentence, and the in-game
checks of [scripting.md](../scripting.md#6-tests-and-benchmarks) are recorded in the exit report this issue
produces. It is the proof the milestone is over, and the reference resource later milestones copy.

## Scope

- One sample resource exercising, in one package: a `shared_script`, a server script and a client script; a
  declared `client_to_server` and `server_to_client` event with fields; an export called from a second
  resource; a command with typed arguments; a replicated state bag on an entity; a `CreateThread` timer loop;
  and a `[limits]` block.
- The in-game half of that run reaches the client the way a real join does: the server advertises the
  sample, the client fetches and verifies it through M6-027 (§4.6 of scripting.md), and only then does
  the client script run. The CI half may use a local package; the recorded in-game half may not.
- Small proofs of the two server-side additions in the same run: the sample writes a KVP key, the server
  restarts, the key reads back (M6-028); and a restricted sample command runs from a bot whose dev
  identifier holds the ACE and is refused without it (M6-029).
- The recorded run: server console transcript plus the in-game recording, with build id and layer, for each
  of the four in-game checks of [scripting.md](../scripting.md#6-tests-and-benchmarks).
- The exit report: a short section under `docs/plan/` recording each criterion with its evidence (command,
  transcript, or histogram). The document to receive it is an open question below.
- A `cargo test` that starts the sample on the server host and drives it through `sixm-bot`, so the run is
  reproducible in CI without the game.
- Negative cases in the same run: a schema-violating payload (dropped, counted, field named) and a `while
  true` loop (budget error with `resource:file:line`), both shown in the server console and in the
  in-game dev console; the overlay copy is M7-016's.

## Out of scope

- Headless resource tests as a product feature (`sixm test`, the `sixm.test` module): M7-011, moved from M6.
- The DAP debugger: Later.
- UI pages of the sample resource: M7. The sample may reserve a `ui_page` key, but no page is required here.
- New machinery: anything this run exposes as missing is filed against the owning M6 issue, not fixed here
  except where the fix is the sentence being tested.

## Acceptance criteria

- `cargo test -p sixm-scripting --test exit_sample` starts the sample on the server host with a fake client,
  fires the declared events, calls the export from a second resource, runs the command and reads the state
  bag, all green in CI.
- In game, recorded in the exit report with build id and layer: the client script of the sample spawns and
  moves a ped (M6-011's check) within the same run — with the sample package itself delivered by
  M6-027's fetch-and-verify path (first join transfers, recorded byte count; rejoin transfers none),
  not copied onto the client by hand.
- Recorded: a schema violation is reported with the event name and the offending field, and a CPU overrun
  with `resource:file:line` and a trace, in the server console and in the in-game dev console, identical in
  both.
- Recorded: `resmon` output for the sample exported as NDJSON, one line per resource per second, and the
  client row stays under the 0.4 ms script slice over a 60 s session.
- Recorded: an edit to the sample reloads in the running game and the frame-time histogram shows no stutter
  against the no-reload baseline (M6-014's check).
- `sixm_client_script_cpu_us` p99 stays inside B1's 1 ms for the whole run, read from the metrics line of
  the same session.
- The exit report exists and every criterion above has its evidence quoted or linked in it.

## Notes / references

- Spikes that can change this issue: M1-010 and M1-003 (both decide what the recorded client numbers mean),
  M1-005 (the spawn wrapper's shape, which the in-game check exercises).
- Budget mapping: this is the run where B1 is checked as a whole, not per component: 1 ms of added game
  frame cost, with scripts at 0.30 ms initially
  ([architecture.md](../architecture.md#one-client-frame)).
- Open question: where the sample resource lives. No module tree in the plan names a path for a sample or
  example resource, and `crates/*/examples/` would put it inside a crate rather than beside the resources
  it is meant to resemble. Options are a top-level `resources/` directory or `data/resources/`; the owner
  decides, and the exit report records the choice.
- Open question: which `docs/plan/` file receives the exit report. M6 has no exit-report section anywhere
  yet; candidates are a new section in [scripting.md](../scripting.md) or a report beside the milestone
  list. Recorded rather than invented.
