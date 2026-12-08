# Per-resource origins and resource file serving

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M7-002
- Budget: none

## Context

Work order row 7 of [ui.md](../ui.md#5-work-order). Every UI page is loaded from
`https://<resource>.sixm/` and served from the resource package in memory; no socket is ever opened, and
every request that is not a declared file of that package is a 404
([ui.md](../ui.md#2-ui-pages-origins-and-file-serving)). This is the mechanism behind two D7 controls:
"one origin per resource" and "every other scheme aborted before the socket layer"
([security.md](../security.md#11-cef-hardening) items 1, 3 and 5). The layer's sandbox does not cover
Chromium's sockets (`third_party/larp/crates/larp-loader/src/windows.rs:238-250`), so the default-deny
policy is ours to enforce.

## Scope

- `crates/adapters/ui-cef/src/handler/request.rs`: the `.sixm` request handler.
  - Path normalization: rejects `..`, absolute paths, drive letters, backslashes and percent-encoded
    separators with 404.
  - Allowlist: only `ui_page` and the files declared in the resource manifest's `files`; anything else in
    the package is 404.
  - `Content-Type` from the extension table (`.html`, `.css`, `.js`, `.mjs`, `.wasm`, `.json`, `.png`,
    `.jpg`, `.svg`, `.woff2`; anything else `application/octet-stream`).
  - `Cache-Control: no-store` while the resource is in developer mode (D18 hot reload), `immutable`
    otherwise.
  - The `/__callback/<name>` endpoint, whose validation and reply body are M7-015.
  - Every other scheme (`http`, real `https`, `ftp`, `ws`) aborted before the socket layer; `data:`,
    `blob:` and `about:blank` allowed.
- `crates/adapters/ui-cef/tests/request.rs`: path and allowlist tables against a fake package.
- `crates/adapters/ui-cef/tests/origin.rs`: resource name to host label.
- The pack-time name rule: a resource that declares `ui_page` must have a DNS host label or the packer
  refuses it, so the failure lands at pack time and never at run time
  ([ui.md](../ui.md#2-ui-pages-origins-and-file-serving)). The packer is
  `crates/core/resources/src/bundle.rs`, an M6 crate; this issue adds the rule there.

## Out of scope

- CSP headers and navigation blocking: M7-009.
- Callback validation, limits and reply envelopes: M7-015.
- Serving from the on-disk cache, range requests, compression.
- Any capability that widens `connect-src`: see Notes.

## Acceptance criteria

- `cargo test -p sixm-ui-cef --test request` covers, for each row: `..`, an absolute POSIX path, a drive
  letter, a backslash, `%2e%2e`, `%2f`, an undeclared file inside the package, an unknown extension; every
  rejection is a 404 with the documented body, and `ui_page` plus each declared file is a 200 with the
  expected `Content-Type`.
- `cargo test -p sixm-ui-cef --test origin` asserts `hud` maps to `https://hud.sixm` and `my-resource` to
  `https://my-resource.sixm`, and that `Hud`, `hud_ui`, `-hud`, `hud-`, a 64-character name and `app` are
  all refused, through the same function the packer calls.
- Pack-time refusal: packing a resource with `ui_page` and the name `hud_ui` fails with an error naming
  the rule; packing `hud` succeeds. Run as a `cargo test -p sixm-resources` case added by this issue.
- Serving a 64 KiB page file through the handler in-process, with no game and no CEF window, completes in
  at most 2 ms, asserted inside the test ([ui.md](../ui.md#6-tests)).
- A test requests `https://example.com/x` and `http://hud.sixm/index.html` through the handler and asserts
  both are aborted with no network call, which is the default-deny property
  [security.md](../security.md#11-cef-hardening) item 3 requires.
- `no-store` versus `immutable` is asserted for a descriptor with `dev = true` and `dev = false`.

## Notes / references

- Spikes that can change this issue: M1-008 (which `cef-rs` version provides the scheme handler and its
  response callbacks; whether one browser with cross-origin iframes keeps the origins apart).
- Open question: the pack-time rule belongs to `crates/core/resources/src/bundle.rs`, an M6-owned crate,
  but no M6 issue lists it. Either M6-003 grows by one validation rule or this issue edits that file; the
  issue needs the owner's decision so two people do not add it twice.
- Open question: the manifest field is `ui_page` (singular, [scripting.md](../scripting.md#8-the-manifest))
  while [security.md](../security.md#11-cef-hardening) mentions `ui_pages` in passing; the singular is what
  the schema and the parser say, and this issue follows the schema.
- Remote-origin capability: [security.md](../security.md#5-work-order) row 17 names one, while
  [security.md](../security.md#11-cef-hardening) item 5 says there is no v1 path that widens
  `connect-src`. This issue implements the item-5 behaviour; see M7-009's notes for the conflict.
