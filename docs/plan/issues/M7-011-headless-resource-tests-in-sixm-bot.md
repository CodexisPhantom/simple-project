# Headless resource tests in `sixm-bot`

- Milestone: M7 — UI v1
- Labels: owner/dev-b, area/sixm-bot, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M3-008, M6-011, M6-015
- Budget: none

## Context

Work order row 21 of [scripting.md](../scripting.md#5-work-order), moved from M6 to M7 by
[ADR-0018](../decisions/0018-scripting-experience.md) item 7, whose whole point is that a resource's
behaviour becomes testable at all: client scripts run against `sixm-bot`'s fake game with no rendered
frame, server scripts against an in-process server with the real tick
([scripting.md](../scripting.md#77-headless-resource-tests)). It is also what makes the UI testable without
a game: [ui.md](../ui.md#6-tests) asks that "a resource with `ui_page` runs headless: descriptors,
callbacks and limit errors checked with no CEF". Because the bot has no CEF, this issue is the only place
bridge behaviour is exercised in CI.

Owner is dev B: the runner, the fake game and the CLI belong to the server side, and the UI crates are not
involved.

## Scope

- The `sixm.test` Lua module: `Test(name, fn)`, `Expect(v):toBe(x)`, `ExpectType`, `After(ms, fn)`,
  `MockEvent(name, payload)`, installed into a resource's state only when tests run.
- `apps/bot/src/`: the test-runner support that boots the fake game client, runs a resource's `tests/` and
  collects results. No module for it exists in the plan's bot tree yet.
- `apps/cli/src/command/test.rs`: the `sixm test [path]` command, TAP-like output, non-zero exit on
  failure.
- `crates/core/game-api/src/fake.rs` (`FakeGame`, feature `fake`) as the client backing, plus the
  descriptor and bridge stubs a `ui_page` resource needs so `SendNUIMessage`, `RegisterNUICallback` and
  `SetNuiFocus` exist with no backend.
- `crates/core/scripting/src/host.rs`: the client host wiring the tests drive.

## Out of scope

- Any CEF process, window or real composite: the bot has none, by design.
- A test generator or a second assertion library; `sixm.test` is five functions.
- Resource test discovery in editors, watch mode, coverage.
- The DAP debugger: moved to Later by the same ADR.

## Acceptance criteria

- `sixm test` on the scaffolded example resource runs its server spec against the real tick and its client
  spec against `FakeGame`, prints TAP-like output, and exits 0; a failing spec exits non-zero and the
  output names the spec and the assertion ([scripting.md](../scripting.md#6-tests-and-benchmarks) row 21).
- Unit tests: the runner finds spec files in a deterministic order, and a spec that throws is a failure
  rather than a crash of the runner.
- Integration: a server spec asserts replicated state; a client spec spawns a ped through the fake game,
  moves it and asserts the coordinates.
- `sixm test` runs in CI for the example resource and a red spec turns the job red, quoted in the pull
  request.
- UI headless: a resource with `ui_page` starts, its descriptor is accepted, `SendNUIMessage` is a no-op that
  records calls, a registered callback is invoked from a mocked page event, and the limit errors
  (`unknown_callback`, over-size, over-rate) are the same errors a live client reports
  ([ui.md](../ui.md#6-tests)).
- The bot binary carries no CEF: `cargo tree -p sixm-bot` lists no `cef` crate, asserted in the test or in
  the CI script and quoted.
- TAP output is parseable: a test parses the output of a known-good run and counts the assertions.

## Notes / references

- Spikes that can change this issue: M1-008 (if the headless path must reject descriptors the live client
  would accept, e.g. when shared textures are unavailable, the stub set changes with the spike's result).
- Open question: neither [scripting.md](../scripting.md#1-crates-and-modules) nor
  [networking.md](../networking.md#1-crates-and-modules) has a file for the `sixm.test` module or for the
  bot-side runner. Candidates `crates/core/scripting/src/test.rs` (one module per concept, as
  [scripting.md](../scripting.md#1-crates-and-modules) requires) and a new `apps/bot/src/test.rs`; both need
  one line in the plan before the issue starts, because `apps/` holds no logic (rule 6).
- Open question: spec file discovery has no convention (name glob, directory, manifest key). The manifest
  schema in [scripting.md](../scripting.md#8-the-manifest) has no `tests` key either; one of the two must
  gain it.
- Open question: `sixm test` needs a resource package, which is M6's parser and store; the CLI command is
  thin, but the runner's error messages will duplicate `sixm-resources::lint` findings unless the two share
  the rendering.
