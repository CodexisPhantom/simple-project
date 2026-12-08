# M7 exit test: UI page end to end with B2 and B4 recorded

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui, type/test, platform/windows, status/provisional
- Size: S
- Depends on: M7-003, M7-004, M7-005, M7-006, M7-007, M7-008, M7-010, M7-012, M7-015
- Budget: B2 (<= 0.05 ms per present), B4 (<= 250 MB for CEF processes)

## Context

This issue owns the M7 exit criterion, verbatim from [milestones.md](../milestones.md#m7--ui-v1): "a resource
UI page shows in game, receives a message from a client script and posts a callback back; focus captures and
releases input; CEF starts only when needed; CEF RAM within B4; present hook within B2 with FG on and off."
No single implementation issue can hold that sentence, so it lives here as one recorded run.

It follows the shape of the M4 exit test ([milestones.md](../milestones.md#m4--sync-v1--mvp)): one script, one
recorded session, numbers attached. The page fixture is a real FiveM NUI page ported unchanged, which is also
how ui.md open question 11 gets answered.

## Scope

- The test resource: a ported FiveM NUI page with a message handler and one callback, its `resource.toml`
  declaring `ui_page`, the callback and the schema, and a client script that sends one message per second and
  logs the callback result.
- The run script: start a developer-mode server with that resource, start larp on 1.0.2.1, connect, exercise
  show, hide, focus grant, typing, focus release, callback round trip, and one resize.
- The record: build id, layer, CEF version, config block, `sixm_client_present_cost_us` and
  `sixm_client_frame_cost_us` histograms, PresentMon p50/p99 with and without SixM, the summed CEF working
  sets at 1 and 4 pages, and the screenshot of the page in place.
- The written result: the measured numbers replace the "initial" values they confirm in
  [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout) and
  [ADR-0015](../decisions/0015-performance-budgets.md) where they differ, and the run is linked from the M7
  exit report.

## Out of scope

- Automated CI for the in-game part: the D1 exit test is manually driven for the same reason, and the headless
  half is M7-011's.
- Proton: the Linux client is M10, gated on M1-012.
- Any fix beyond a one-line config default; a budget miss is a finding, recorded, with a follow-up issue.
- A second run per layer: larp is the reference; larp-amd and ReVictory are checked only if the present hook
  differs, per M1-007's result.

## Acceptance criteria

- A page shows in game: the resource's page is visible at the declared rect, over the game, with the right
  alpha, compared to a reference screenshot; the file is attached to the run record.
- A message round trip works: a client script `SendNUIMessage` reaches the page, the page posts a callback, the
  Lua handler returns a value, and the `fetch` resolves with it; the log lines of both sides are in the record.
- Focus captures and releases input: a scripted 100-iteration sequence shows no game action while typing and no
  key lost after release.
- CEF starts only when needed: a session with no UI resource never maps `libcef.dll` (module list captured),
  and connecting to the UI server starts it once.
- B4: the summed working set of all CEF processes is at or below 250 MB at 1 page and at 4 pages; if it is not,
  the page cap drops and the record says so.
- B2 with frame generation on and off: `sixm_client_present_cost_us` p99 at or below 50 µs and PresentMon
  p50/p99 within noise of the no-UI baseline, in both configurations, with `LARP_FG_BACKEND` recorded per run.
- Resize, alt-tab and a resolution change with the page visible: no crash, no black frame longer than one
  present, texture re-opened once.
- The written result exists: a `docs/plan` edit with the measured numbers and the answers to ui.md open
  questions 10, 11 and 12 where the run settles them, plus one line per open question it does not.

## Notes / references

- Spikes that can change this issue: M1-007 (which backends the FG-on half can be run against), M1-008 (the
  CEF version, the memory split and the paint path everything above assumes), M1-009 (the input behaviour the
  focus sequence exercises), M1-012 (whether a Proton run can be added to the record now or only in M10).
- Resolved in session C: B4 is measured at 4 UI pages, the `max_pages` value of
  [ui.md](../ui.md#2-ui-pages-origins-and-file-serving), and
  [performance.md](../performance.md#how-each-budget-is-measured) now says four, so the record quotes the
  run at four materialized pages.
- Open question: whose machine, and which GPU. PresentMon numbers are only comparable within one machine
  profile, the way [performance.md](../performance.md#m9-method-max-players-per-process) treats the M9 curve;
  the record needs the profile stated or the numbers are not reusable.
- Open question: ui.md question 11 (do FiveM pages assume they own the viewport) is answered only by the ported
  fixture. If the page needs CSS changes to render inside the iframe, that is a user-visible incompatibility and
  belongs in the FiveM difference table of [scripting.md](../scripting.md#6-fivem-concepts-kept), not only in
  this issue's notes.
