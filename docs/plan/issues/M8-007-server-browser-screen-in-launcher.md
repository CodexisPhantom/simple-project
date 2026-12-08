# Server browser screen in the launcher

- Milestone: M8 — Central services
- Labels: owner/dev-a, area/launcher, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M5-001, M8-013, M8-014
- Budget: none

## Context

The browser is the last screen of the launcher's first-run story: a fresh user should never need a
server address. It reads the same endpoints the in-game browser will read in M7
([services.md §7](../services.md#7-server-browser-api)), through
`sixm_security::services::ServicesClient::browse` (M8-014), and it must never be the reason the launcher
stops being a launcher: the window stays interactive in a second and the process stays under 80 MB
([launcher.md §13](../launcher.md#13-numbers-in-this-document)).

Per the app rule ([00-context.md](../../bootstrap/00-context.md) §5.3 rule 6) the screen holds no
policy: rows, paging and filters are a thin binding over the response types, and anything worth a test
lives in `crates/core/security/src/services/api.rs` (query encoding) or in `sixm-central` (the
arithmetic, M8-013).

## Scope

- `apps/launcher/ui/browser.slint`: the row list, the filter bar (region, tag, protocol, name
  substring), the sort selector (players online, name) and the empty/error states.
- `apps/launcher/ui/app.slint`: route to the browser screen from the Home screen's Connect action.
- `apps/launcher/src/screens/browser.rs`: screen state — page cursor, active filters, selection, and
  the two non-optimistic states (loading, offline master list).
- `apps/launcher/src/screens.rs`: the screen enum entry and transitions; no policy.
- `apps/launcher/src/wiring.rs`: build the real `ServicesClient` from the launcher config and pass its
  `browse` into the screen callbacks.
- `apps/launcher/src/config.rs`: the services base URL setting, defaulted and overridable.
- `crates/core/security/src/services/api.rs`: `BrowseQuery` → query string encoding, one function,
  tested (shared with M8-013's handler tests).

## Out of scope

- The browse and detail endpoints themselves, their filters, pagination and staleness window: M8-013.
- The `ServicesClient` transport, retry and error mapping: M8-014.
- Logging in, tokens and the account UI: M8-008.
- Joining: producing the `ConnectTarget` from a selected row, the join ticket and the launch file: M8-017.
- An in-game browser: M7.
- Pinned TLS trust for the services endpoint (see Notes: no document decides it).

## Acceptance criteria

- `cargo test -p sixm-security services::api::tests::browse_query_encoding` pins the query string for
  every filter combination, including the substring escape and an empty filter set, so the launcher and
  the services handler cannot drift.
- The screen renders a real page list against a local services instance seeded with 2 000 listings:
  manual check recorded in the pull request — page 1 shows 50 rows in the chosen order, page 2 loads on
  scroll, a region filter reduces the set to the seeded count for that region, and the count matches
  what `curl` returns for the same query.
- Stopping the services and pressing refresh shows the offline state with one line of cause and a retry
  action, and does not block the window: manual check, recorded with a screenshot in the pull request
  (services.md §6 row 19's "offline master list" case, moved to the launcher where the UI lives).
- Cold start stays interactive within 1 s and RSS stays at or below 80 MB with the browser screen open
  on 2 000 listings: measured with the launcher's own log line and Task Manager, both numbers recorded
  in the pull request ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- Browsing works without an account: the request carries no credential and the screen shows the same
  rows logged out as logged in (the endpoint accepts an optional access token, M8-013).
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` green;
  `cargo test -p sixm-layers` unchanged (this issue adds no layer logic).

## Notes / references

- Spikes that can change this issue: none for the network path — the launcher is a separate desktop
  process with its own network stack, so M1-006 (outbound QUIC from the DLL) does not apply. The 90 s
  staleness window it displays is a services number, not a spike result
  ([services.md §7](../services.md#7-spike-dependencies)).
- Open question, needs a decision before the code: how the launcher trusts the services' TLS endpoint.
  [services.md §6.4](../services.md#64-anti-spoofing) says the launcher "reaches the services over TLS
  with a pinned public key set" without saying whether that is the WebPKI chain (ACME certificates, per
  its open question 1) or a pinned SPKI. It matters here twice: for a self-hosted dev instance (accept a
  test certificate or not) and for what the user sees when the certificate is wrong.
- Open question: no module in the launcher tree owns a cached listing page or a "recent servers" merge.
  `apps/launcher/src/config.rs` is the smallest home; if the owner wants caching, the tree needs a row.
- Related: [launcher.md §11](../launcher.md#11-ui-screens-slint) (the screen table),
  [launcher.md §5](../launcher.md#5-work-order) rows 18-20,
  [services.md §7](../services.md#7-server-browser-api) (the ≤ 230 B listing and the 50-row page).
