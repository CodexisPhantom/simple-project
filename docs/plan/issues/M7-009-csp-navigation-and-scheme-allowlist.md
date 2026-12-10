# CSP, navigation and scheme allowlist

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M7-004, M7-012
- Budget: none

## Context

Work order row 17 of [security.md](../security.md#5-work-order), done when "a page cannot reach a remote
host, another origin, or a file". Items 1 to 6 of [security.md](../security.md#11-cef-hardening) are the
whole isolation story if Chromium's renderer sandbox cannot stay enabled inside a layer-run game, which is
what M1 spike 8 decides; that makes this issue the load-bearing one for a malicious UI page rather than a
polish step. The serving rules themselves are M7-004; this issue adds the policy enforced on top: CSP
injected by the response, navigation blocked, new windows and downloads refused, dev tools out of release
builds, and the scheme allowlist asserted end to end.

## Scope

- `crates/adapters/ui-cef/src/handler/navigation.rs`: `LoadError` handling, console messages routed to
  `tracing`, crash reporting, navigation blocked to anything but the page's own origin, new windows and
  downloads refused.
- `crates/adapters/ui-cef/src/handler/request.rs`: the CSP header on every served page:
  `default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'`.
  `connect-src 'self'` (not `'none'`) is required for the page's own callback `fetch` to
  `/__callback/<name>` to work at all, and it opens no socket: `'self'` here is this resource's
  `.sixm` origin, which the handler serves in-process (§2 of [ui.md](../ui.md#2-ui-pages-origins-and-file-serving)).
  [security.md](../security.md#11-cef-hardening) item 5 states the same rule. This issue implements
  `'self'`, byte for byte as above, and the acceptance test below pins the string so the difference
  is a deliberate, visible decision, not drift.
- `crates/adapters/ui-cef/src/app.rs`: the scheme allowlist (only `https` for `.sixm` hosts plus `data:`,
  `blob:`, `about:blank`), and dev tools compiled out of release builds.
- `CefConfig::no_sandbox`: one place, set from spike 8's result, with the reason recorded next to it.

## Out of scope

- The request handler's path and allowlist rules: M7-004.
- Bridge message limits and schema checks: M7-015.
- A `ui.network` capability of any kind; see Notes.
- Renderer sandbox behaviour under Proton: M1-012 and M10-003.
- Anything the layer's own sandbox does (`third_party/larp/crates/larp-loader/src/windows.rs:238-250`
  filters the title's imports only).

## Acceptance criteria

- A unit test asserts the exact CSP header string on `/index.html`, on a `.css` and on a `.json` response,
  byte for byte, including `connect-src 'self'`, so a loosened (or tightened-to-broken) policy fails a test.
  The same-origin callback fetch still succeeds with that header in place (asserted with the bridge
  round trip, M7-015), and a fetch to any other host is blocked before the socket layer.
- Integration, the row's "done when": a page that calls `fetch('https://example.com/x')` is blocked by CSP
  and the request never leaves the process; a `hud` page that requests `https://other.sixm/x` receives no
  data from another resource's package; a page that sets `location = 'https://example.com'` gets a
  `LoadError` and stays on its own origin; a page that requests `file:///C:/Windows/win.ini` is refused.
  Four assertions, three of them runnable in `crates/adapters/ui-cef/tests/request.rs`, the navigation one
  in game with dev tools open, recorded in the M7 exit report.
- A `LifeSpanHandler` test with a mock asserts `window.open`, a target-blank link and a download are all
  refused, and that the refusal is logged once per event.
- `cargo build -p sixm-ui-cef --release` contains no dev-tools entry point: a `#[cfg(debug_assertions)]`
  gate and a symbol check in the CI release job, quoted in the pull request.
- `no_sandbox` is decided by spike 8's written result, appears in exactly one place, and if the sandbox is
  off the security consequence is stated in the issue and handed to
  [security.md](../security.md#11-cef-hardening) item 7 as an accepted risk.
- A page cannot read another resource's `localStorage` or DOM: in game, with two pages materialized, a
  cross-origin read from one to the other throws and is visible in dev tools.

## Notes / references

- Spikes that can change this issue: M1-008 (does the renderer sandbox survive inside a layer-run game, and
  does OSR plus site isolation give one renderer per origin; if not, the isolation claim weakens and
  per-resource browsers come back as the answer to ui.md question 4), M1-012 (the same question under
  Proton, where the sandbox may be off entirely).
- Resolved in session C: [security.md §11](../security.md#11-cef-hardening) wins — there is no remote
  origin in v1, work order row 17 no longer names a remote-origin capability, and this issue implements
  item 5 unchanged.
- Open question: [security.md](../security.md#open-questions) question 1 says the sandbox question "needs
  an answer before M7 starts". Spike 8 answers it; if the answer arrives late, this issue is blocked rather
  than reordered.
- Open question: whether the CSP is injected on every response or only on documents. Header injection on
  `.js` and `.json` is harmless and simpler to test, but Chromium ignores it there; the test above pins the
  behaviour deliberately.
