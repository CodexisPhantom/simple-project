# Diagnostics report upload endpoint

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/security, type/feature, status/provisional
- Size: M
- Depends on: M8-003, M8-009, M8-016
- Budget: none

## Context

M5-008 produces the diagnostics zip and says uploading is "M8's report endpoint … a separate
explicit action"; [launcher.md §10](../launcher.md#10-log-and-crash-dump-export) and
[observability.md §8](../observability.md#8-launcher-export) say the same. No M8 issue designed
it. The design is now [services.md §8.1](../services.md#81-diagnostics-report-upload): explicit
user action, authenticated, capped, scanned, admin-only fetch, 30-day retention. This issue
builds the services half; the launcher's upload button is M5/launcher-owner work (see Notes).

## Scope

- `crates/core/central/src/report.rs`: `POST /v1/reports/diagnostics` — access-token auth;
  reject non-zip or zip without `manifest.txt`; 100 MB body cap (413, nothing stored); scan text
  entries for credential-shaped patterns (`token=`, `password=`, `license_key=`, bearer tokens)
  and reject with a static error naming the pattern class, storing nothing; record dump presence
  from the manifest without scanning binary entries.
- Storage: configured directory, one `<report-id>.zip` per report; metadata table
  `{ id, account_id, bytes, created_at, manifest_summary }` in the `session` schema's family
  (new migration; schema name is this issue's call, stated in the PR).
- Fetch: admin-token-only `GET /v1/reports/diagnostics/{id}` streaming the stored zip; no other
  route reads stored reports.
- Limits wired with M8-009: 5/h and 10/day per account, 500 MB stored per account (oldest-first
  refusal, never silent eviction of someone else's or the same account's un-deleted report —
  refuse the new upload and say why).
- Deletion: rows+files removed at 30 days by M8-016's periodic pass (this issue adds the pass
  entry and its test).
- Audit line per accepted/rejected upload: account id, bytes, reason class. Never file names
  the client supplied beyond a length, never zip contents.

## Out of scope

- The launcher button, consent text, and calling code (launcher owner; `ServicesClient` gains
  `upload_diagnostics` here so the call exists when the UI lands).
- Automatic or crash-triggered upload (explicitly rejected, §8.1).
- Virus scanning, content moderation, public/support-ticket integration: none in v1.
- Redacting binary entries (minidumps): unscannable by construction; recorded, admin-only, 30-day.

## Acceptance criteria

- `--test report_flow`: valid zip accepted and fetchable with admin token only (no token / user
  token ⇒ 404-or-403 static shape, asserted); missing `manifest.txt` rejected, nothing on disk;
  101 MB body ⇒ 413, nothing stored; a zip whose `launcher.log` contains `token=abc` rejected with
  the pattern class named and nothing stored.
- Limits: 6th upload in an hour and 11th in a day return `429` with `Retry-After` (M8-009 table);
  account at 500 MB stored is refused with the quota named.
- Retention: with the injected clock, a report at 29 days exists (file+row) and at 31 days both
  are gone; the pass logs counts only.
- `report::tests::reject_path_stores_nothing` also asserts no orphan file after a mid-write
  failure (temp file + rename, rename only after scan passes).
- No credential-shaped string from a rejected fixture appears in any log line (tracing capture).

## Notes / references

- Launcher side: the **Send to SixM** button and consent text in [launcher.md §10](../launcher.md) call
  `ServicesClient::upload_diagnostics`; building that button is part of this issue's launcher half.
- Spikes that can change this issue: none.
- Related: [observability.md §8](../observability.md#8-launcher-export) (the 100 MB cap's home),
  [security.md §3.1](../security.md#31-stride-by-component) (report-upload row).
