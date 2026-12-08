# Host page and per-resource frames

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M7-002, M7-004
- Budget: none

## Context

Work order row 8 of [ui.md](../ui.md#5-work-order). D10 fixes one browser with one isolated frame per
resource: a browser per page would multiply the browser-side allocation in the game process and break the
D15 headroom. So the client owns a single `CefBrowser` showing SixM's own host page at `https://app.sixm/`
(label `app` reserved), and each materialized UI page is a full-viewport `<iframe>` inside it, created and
positioned by the host script through `postMessage`
([ui.md](../ui.md#2-ui-pages-origins-and-file-serving)). The request handler that serves those iframes is
M7-004; this issue is the browser and the frames.

## Scope

- `crates/adapters/ui-cef/src/browser.rs`: the single `CefBrowser`, its host page, its request context, the
  `app` label, creation after the request context exists.
- `crates/adapters/ui-cef/src/frame.rs`: one iframe per `PageDescriptor`: creation at
  `https://<resource>.sixm/<page>`, rect, z-order, visibility, load, reload, destruction.
- Materialization policy: a page exists only while visible; on hide it stays loaded until `idle_page_secs`,
  then the iframe is destroyed and its DOM state is gone (a resource that needs state across hides keeps it
  in Lua). At most `max_pages` loaded at once, least recently shown evicted first.
- DPI: device scale factor `GetDpiForWindow(hwnd) / 96.0` pushed with `SetDeviceScaleFactor` at start and
  on `WM_DPICHANGED`; every page rect travels in CSS pixels and is scaled at draw time in one place.
- `CefBackend` implementing `UiBackend::create_page`, `destroy_page`, `set_visible`, `resize` over these two
  modules.

## Out of scope

- The paint path and texture tokens: M7-003.
- The state machine that decides when to create a page: M7-007.
- The request handler, the origin rule and the file allowlist: M7-004.
- CSP and navigation blocking: M7-009.
- The bridge, including what the host script does with a message: M7-015 and M7-008.

## Acceptance criteria

- The host page is loaded from `https://app.sixm/` and `app` is refused as a resource name by the same rule
  `crates/adapters/ui-cef/tests/origin.rs` asserts for M7-004.
- A `PageDescriptor` produces exactly one iframe, and the recorded backend calls are create, set size, set
  visible: a unit test with a mock browser host.
- Hiding a page keeps the iframe for 29 s and destroys it at 30 s; five descriptors with `max_pages` 4
  generate four iframes and evict the least recently shown (fake clock).
- Rect and z-order: a page at CSS rect (0, 0, 1920, 1080) at scale 1.5 produces the expected draw rect, and
  two pages at different z-order are drawn in the order the frame carries.
- DPI: a `WM_DPICHANGED` to a different scale calls `SetDeviceScaleFactor` once with the new value and is
  followed by one `WasResized`.
- Reload: a resource restart destroys the iframe and creates a new one against the new package version; the
  old iframe is gone (iframe count asserted).
- In game: with four pages materialized at 1920x1080, the CEF renderer process count equals the page count
  plus the host page's renderer, which is D10's isolation claim measured rather than assumed (recorded
  together with M7-003's memory reading).
- Open question materialized as a test fixture: a ported FiveM NUI page with a fixed-position layout renders
  correctly inside the host page's iframe without the resource changing its CSS (ui.md question 11).

## Notes / references

- Spikes that can change this issue: M1-008 (do cross-origin iframes in one browser with OSR give one
  renderer per resource; if not, one browser per resource behind the same `UiBackend` and this issue's
  shape changes), M1-012 (Proton's DPI reporting and iframe behaviour).
- Open question: [ui.md](../ui.md#2-ui-pages-origins-and-file-serving) says a hidden page keeps its DOM
  until `idle_page_secs` while open question 10 asks whether the renderer retention breaks B4 at four pages,
  in which case the value must be zero. This issue is where the answer becomes config.
- Open question: the host page is "shipped with SixM, not part of any resource" but no crate tree lists it
  (no `apps/client/assets/` or similar path). Where the host page's HTML lives, and how it is served, is
  undocumented; M7-004's handler can serve it from a string constant, which is the simplest answer, but it
  is a decision this issue needs before writing code.
- Open question: `MAX_QUADS` (M7-001) and `max_pages` must agree; two pages per entry in the frame is the
  plan's rule, so a config change must fail loudly rather than silently drop a quad.
