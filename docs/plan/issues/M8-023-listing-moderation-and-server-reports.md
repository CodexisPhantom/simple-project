# Listing moderation: reserved names, report-a-server, takedown ladder

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: M
- Depends on: M8-006, M8-013
- Budget: none

## Context

A listing sends players somewhere, and its name, tags and player count are the operator's own
unverified strings (services.md §6.4). Before this issue the only controls were the license
gate and signature checks: impersonation-by-name, slur tags, and fake player counts had no
recourse short of full license revocation. The ladder is designed in
[services.md §6.4 items 7–8](../services.md#64-anti-spoofing) and §6.1 (reserved names).

## Scope

- Registration validation (in `listing.rs`, M8-006's handler): name/tags reject control
  characters; reserved names (`sixm`, `official`, published variant list in config) refuse
  registration with a static error. Heartbeat count bound: `players_online > max_players`
  (capped licenses) rejected/clamped per §6.4 item 7 — this issue picks reject-with-metric or
  clamp, states which in the PR, and keeps ticket minting's cap gate (M8-005) consistent.
- Migration `0005_moderation.sql`: `listing.server.moderation` (0 ok / 1 flagged / 2
  delisted-by-moderation), `implausible_count` metric counter (in-process, §13), and
  `listing.server_report { id, server_id, reporter_account_id, category, text ≤512 B,
  created_at }`.
- `POST /v1/server-reports` (access token; 5/day per account, 20/day per IP — M8-009 table):
  store report; 5 distinct reporters within 7 days against one server ⇒ `moderation = 1`.
- Browse (M8-013's query): flagged and moderation-delisted rows are absent from `GET /v1/servers`
  and detail; moderation state is never serialised in responses.
- Admin actions (admin token, §5 services): clear flag → `moderation = 0`; delist →
  `moderation = 2` (row stays, heartbeats still processed, listing hidden; license untouched,
  tickets still minted — unlike revocation, which is the last rung and kills minting);
  license revocation remains M8-004's path and is linked, not duplicated.
- Retention: reports deleted at 90 days by M8-016's pass (entry + test here).

## Out of scope

- Automated slur filtering of names/tags beyond the reserved list (a wordlist arms race with
  false positives on legitimate names; reports + review are the v1 control).
- Verifying player counts against anything observable (impossible without breaking property 1;
  §6.4 item 7 states the bound that exists instead).
- Reporter anonymity toward the project team (reports are attributable internally; never
  exposed to the reported operator — asserted below).
- A player-facing moderation UI beyond the launcher's existing browse (launcher owner, Later).

## Acceptance criteria

- `--test moderation_flow`: reserved name registration refused; name with control characters
  refused; 4 distinct reporters do not flag; the 5th flags and the row disappears from browse
  while `GET /v1/servers/{id}` also 404s; admin clear restores it; admin delist hides it across
  a heartbeat (row stays `moderation = 2`, heartbeat still 200s); revocation still works as
  before (M8-004 tests unchanged).
- `moderation::tests::reporter_identity_never_leaks`: browse, detail and heartbeat-ack payloads
  for a flagged server contain no reporter account id and no report text (serialised-bytes assert).
- `moderation::tests::over_cap_count_is_bounded` pins whichever bound the PR chose (item 7) at
  cap and cap+1, and the implausible-jump metric increments on a 0→cap jump between heartbeats.
- Report-rate limits: 6th report in a day from one account ⇒ `429`; same-account duplicate
  reports against one server count once toward the 5-reporter threshold.
- Retention: report aged 91 days deleted by the pass; at 89 days present (injected clock).

## Notes / references

- Honest limit, stated in services.md §6.4 item 7 and repeated here so the PR does not oversell:
  counts are self-reported. The control set bounds capped servers and flags anomalies; it
  cannot prove an uncapped server's count. Fake counts buy browser sort position only.
- Spikes that can change this issue: none.
- Related: [services.md §6.4](../services.md#64-anti-spoofing),
  [security.md §3.1](../security.md#31-stride-by-component) (listing row).
