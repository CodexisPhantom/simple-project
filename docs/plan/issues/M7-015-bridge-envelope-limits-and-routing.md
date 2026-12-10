# Bridge envelope, limits and callback routing

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui, type/feature, status/provisional
- Size: M
- Depends on: M7-001, M6-011
- Budget: B1 (<= 1 ms per frame)

## Context

Work order row 12 of [ui.md](../ui.md#5-work-order). The bridge is the only channel between a page and its
resource, so it carries the whole of D10's "typed messages" and the size, depth, rate and concurrency limits
of [ui.md](../ui.md#6-the-bridge-scripts-and-pages). Rejections must be cheap: a malformed or oversized
message is refused before anything is parsed or copied, and the client never blocks on the bridge. Callbacks
are delivered into the resource's Lua state during the client tick through the same event path as net
events ([scripting.md](../scripting.md#10-events-exports-commands-state-bags-routing-buckets-convars)), which
is where the B1 cost lands.

The WIT declarations and generated stubs are M7-008; this issue is the Rust module behind them and the HTTP
endpoint `/__callback` that M7-004 registers.

## Scope

- `crates/core/ui/src/bridge.rs`: the envelope (version, seq, resource, kind, name, payload), direction and
  schema checks, per-resource counters.
- `crates/core/ui/src/bridge/limits.rs`: 64 KiB per message, depth 32, no `NaN`/`Infinity`, 60/s and
  512 KiB/s script to page, 30/s and 256 KiB/s page to script, 64 outstanding callbacks, and the
  over-limit behaviour: drop, count, one log line per second, `ui:bridge_overloaded` after 60 consecutive
  drops in a second.
- `crates/core/ui/src/bridge/route.rs`: callback routing to a resource, the 5 s reply timeout, and the reply
  bodies `{"v":1,"seq":N,"ok":true,...}` and `{"v":1,"seq":N,"ok":false,"error":{...}}` with the codes
  `unknown_callback`, `invalid_payload`, `busy`, `rate_limited`, `resource_stopped`.
- `crates/core/ui/tests/bridge.rs` and `crates/core/ui/benches/bridge.rs`.
- The `/__callback/<name>` handler body in `crates/adapters/ui-cef/src/handler/request.rs`, which M7-004
  declares and this issue validates.

## Out of scope

- The WIT interface, the Lua stubs and the `.d.ts`: M7-008.
- Running the Lua handler: M6-011 owns the client host; this issue calls into it.
- WebSocket or binary transport: JSON in both directions is the decision, and a resource author reads every
  message in dev tools.
- The `ui_bridge` fuzz target of [security.md](../security.md#6-tests) item 7; see Notes.

## Acceptance criteria

- `cargo bench -p sixm-ui --bench bridge` with benchmark `bridge/envelope_validate` asserts at most 2 µs per
  message ([ui.md](../ui.md#6-tests)), file `crates/core/ui/benches/bridge.rs`.
- Rejection allocates nothing: a table test over direction (`send` only script to page, `callback` only page
  to script), version mismatch, wrong resource, bad name pattern, depth over 32, `NaN`, and size over 64 KiB
  refuses before parse, with the allocation count asserted zero by a counting allocator.
- Routing is never by the page: a callback whose body claims a different `resource` or a forged `seq`
  than the URL host the handler read is `invalid_payload` (route derives resource from the
  `<resource>.sixm` host, seq is handler-assigned), and a `postMessage` whose `event.origin` is not
  `https://app.sixm` is dropped by the page-side listener contract ([ui.md](../ui.md#6-the-bridge-scripts-and-pages)).
- Limits: token buckets and outstanding-callback accounting are exact at the boundary (the 61st message in a
  second is dropped, the 60th is not), and one resource cannot starve another: two resources, one flooding,
  the second still served.
- Over-limit behaviour: after 60 consecutive drops in a second the resource's script receives
  `ui:bridge_overloaded` exactly once, and the log line rate is one per second per resource (asserted with a
  counter on the log sink).
- Reply contract: `ok:true` carries the handler's payload, `ok:false` carries one of the five codes; a 5 s
  timeout yields `busy`; a resource restart answers every open callback `resource_stopped` and restarts `seq`
  at 1. Integration test over `UiService` with the mock backend.
- `cargo test -p sixm-ui --test bridge` covers the direction, limit and routing tables; the test names are
  quoted in the pull request.
- B1: with 64 callbacks per second driven through the headless harness (M7-011) and in game,
  `sixm_client_frame_cost_us` p99 stays at or below 1000 µs, and the per-resource share is visible in the
  client profiler.

## Notes / references

- Spikes that can change this issue: M1-008 (the typed message shape and whether a per-message size cap
  belongs in `ui.wit` rather than in `sixm-ui`; if one browser cannot keep origins apart, `resource` in the
  envelope stops being a routing key and becomes a security check).
- Open question: [security.md](../security.md#6-tests) item 7 schedules a `ui_bridge` `cargo-fuzz` target in
  M7, but no fuzz crate exists in any module tree and the fuzz crates are separate workspaces. Either a new
  issue creates the crate and the target, or the target waits for the other six in M6. Not silently dropped:
  recorded here because this issue is where the parser it would fuzz lives.
- Open question: [ui.md](../ui.md#6-the-bridge-scripts-and-pages) says the 64 KiB limit "is lowered if the M7
  bench shows a 64 KiB parse costs more than 0.2 ms of the tick budget". The bench above measures
  validation, not parse; the parse cost needs its own measurement inside this issue or the sentence is
  unverifiable.
- Open question: `seq` is per resource and resets on restart, but the page holds its own counter. On restart
  the page's outstanding `fetch` calls are answered `resource_stopped`, so a stale `seq` cannot be mistaken
  for a new message; that assumption needs a test, which the restart case above provides.
