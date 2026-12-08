# Lazy start, draining and shutdown

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui, type/feature, status/provisional
- Size: M
- Depends on: M6-011, M7-001, M7-002
- Budget: none

## Context

Work order row 15 of [ui.md](../ui.md#5-work-order). D10 makes lazy start a requirement, not an
optimization: a client that never connects, and a server with no UI, pay nothing. The state machine
(Dormant, Starting, Running, Draining, Failed) is in
[ui.md](../ui.md#8-lifecycle-process-model-and-install-layout); the awkward part is that
`CefInitialize`/`CefShutdown` are once-per-process while the D1 exit test disconnects and rejoins in one
session, so draining must not shut CEF down. This issue owns the facade `sixm-client-core` talks to and
the page cap policy with it. The scripting side that receives `ui:unavailable` and `ui:page_crashed`
arrives with M6-011.

## Scope

- `crates/core/ui/src/lifecycle.rs`: the state machine, the 10 s start timeout, the page cap and
  eviction, `idle_page_secs`, `idle_shutdown_secs`, the crash window, and the Failed-for-the-session rule.
- `crates/core/ui/src/surface.rs`: `UiService` with `new`, `on_connected`, `on_disconnected`,
  `on_resources_changed`, `set_focus`, `send_message`, `complete_callback`, `tick`, `frame_source`, as in
  [ui.md](../ui.md#2-public-interfaces).
- `crates/core/ui/tests/lifecycle.rs`: every transition of the diagram against the mock backend, plus the
  crash and restart flows.
- Telemetry handed to scripting: `ui:unavailable`, `ui:page_crashed`, `ui:page_failed`,
  `ui:capability_denied` as the events [ui.md](../ui.md#4-flows) names, delivered through the M6-011
  client host.
- `apps/client/src/lib.rs`: the wiring line that builds `CefBackend` and hands `UiService` to
  `sixm-client-core` (the app holds no logic).

## Out of scope

- Creating or destroying pages in CEF: M7-012.
- Choosing the timeout values: they are config, tuned by M7-003 and M7-017's measurements.
- Resource lifecycle itself (start, stop, restart of a resource): M6's
  [scripting.md](../scripting.md#9-resource-lifecycle); this issue reacts to it.
- Restarting the whole client after a UI fault: the game process is never restarted for a UI fault.

## Acceptance criteria

- `cargo test -p sixm-ui --test lifecycle` reaches no state the diagram lacks and covers every transition,
  with a fake clock; the test list is printed in the pull request.
- Dormant is free: with no descriptor declaring `ui_page`, `on_connected` records zero `start` calls on the
  mock backend and reports Dormant.
- Starting times out at 10 s into Failed: a mock backend that never reports loaded yields Failed once, one
  log line, and `SendNUIMessage` becomes a logged no-op that returns Ok.
- Draining never shuts CEF down: a connect, disconnect, reconnect sequence asserts zero backend `shutdown`
  calls and two `start` calls; this is D1's disconnect-and-rejoin in the form a test can hold.
- Page cap: five descriptors with `max_pages` 4 materialize four and evict the least recently shown page,
  asserted with the fake clock and the descriptor order.
- `idle_page_secs` 30 destroys a hidden page, `idle_shutdown_secs` 30 reaches Draining, and neither fires
  at 29 s: two boundary tests each.
- A `Crashed` event reloads the page once and a second crash inside `page_crash_window_secs` marks it
  Failed while other pages keep running; `ui:page_crashed` then `ui:page_failed` are emitted in that order.
- A resource restart (a new descriptor set) destroys the page record, answers its open callbacks
  `resource_stopped`, releases focus if it held it, and restarts `seq` at 1.

## Notes / references

- Spikes that can change this issue: M1-008 (how much memory is retained while Draining; if it exceeds the
  budget, `sixm-ui-helper` becomes the CEF browser process and this state machine changes shape), M1-012
  (whether `CefInitialize` with `multi_threaded_message_loop` works under Proton at all).
- Open question: [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout) describes `Draining` and then
  `Draining --> Running`, but says CEF is never shut down, so what Draining releases is only the pages and
  the request context. Whether a drained process that stays alive still counts against B4 for the rest of
  the session is not stated; M7-010 measures it and this issue records the answer.
- Open question: `ui:capability_denied` is raised "at start" in §10, but the capability check runs in the
  scripting host (M6) before any page exists. Two crates can raise the same event; one place has to own it.
- Open question: the config default `idle_shutdown_secs = 30` and the `Draining` retention measurement
  (ui.md question 5) can disagree; if retention is expensive the value drops to 0, which changes this
  state machine rather than the budget.
