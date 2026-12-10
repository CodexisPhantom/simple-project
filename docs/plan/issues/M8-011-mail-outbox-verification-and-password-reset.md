# Mail outbox, verification and password reset

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: M
- Depends on: M8-002, M8-003
- Budget: none

## Context

Two flows need mail: verifying an address at registration and resetting a forgotten password. Email
delivery is decided — an external transactional provider over its HTTPS API, behind a `Mailer` trait, so
SixM runs no mail server and a fork can plug in its own (the resolved
[services.md](../services.md) open question 2). The provider is a data processor: the address and the
body leave our servers, which is why the retention table names it
([services.md §10](../services.md#10-data-retention-and-privacy)).

The outbox is not defensive programming: a verify mail lost to a provider outage would leave an account
unverifiable, so `account.mail_job` exists and the worker retries five times with backoff
([services.md §3](../services.md#3-accounts-and-sessions), `mail_job`).

Reset is the flow with the sharpest edge: it must consume the secret once, expire in 30 minutes, and
revoke every session of the account, or a stolen mailbox turns into a permanent account takeover.

## Scope

- `crates/core/central/src/mail.rs`: the `Mailer` trait, the provider implementation over HTTPS
  (`reqwest` with `rustls`, per
  [services.md §2.1](../services.md#21-framework-and-database-proposals-for-owner-review)), and a fake
  mailer for tests.
- `crates/core/central/src/mail.rs`: the outbox worker — poll `account.mail_job`, render
  `verify_email` / `password_reset` / `password_changed`, send, stamp `sent_at` **and clear `payload`
  in the same transaction** (a sent job's payload holds a live secret; services.md §9), increment
  `attempts`, retry five times with backoff, log one line per state change.
- `crates/core/central/src/account.rs`: a successful password change enqueues a `password_changed`
  notice to the account address (no secret in it) — a reset the owner never asked for must be
  visible to them ([security.md §9.1](../security.md#91-account-takeover-passwords-reset-enumeration-stuffing)).
- `crates/core/central/src/account.rs`: `POST /v1/accounts/verify` — hash the presented 32-byte secret,
  match, set `email_verified_at`, mark the row consumed; single use.
- `crates/core/central/src/account.rs`: `POST /v1/accounts/password-resets` (always `202`) and
  `POST /v1/accounts/password-resets/{secret}` — set the new password with argon2id through M8-002's
  semaphore and revoke every session through M8-003.
- `crates/core/central/src/session.rs`: the unverified-login path (`403 EmailNotVerified`) enqueues a
  fresh verification mail at most once per hour.
- `crates/core/central/tests/account_flow.rs`: verification and reset through the router.

## Out of scope

- Registration, hashing parameters and lockout: M8-002.
- Minting and rotating tokens: M8-003.
- Expired-secret cleanup and the 30-day purge: M8-016.
- Any mail template editing by operators, bounce handling beyond the attempt counter, and a web page
  for the reset form (v1 links straight to the API from the mail; see Notes).
- The rate limits on the mail routes: M8-009.

## Acceptance criteria

- `cargo test -p sixm-central mail::tests::outbox_retries_and_counts_failures` drives the fake mailer
  through success, one transient failure and five consecutive failures, and asserts `attempts`,
  `sent_at` and one log line per state change (services.md §6 row 8).
- `cargo test -p sixm-central --test account_flow` covers: register → exactly one verification mail with
  one link; verify consumes the secret; a second presentation of the same secret fails; an expired
  secret fails.
- `cargo test -p sixm-central mail::tests::no_duplicate_mail_per_request` asserts one mail per request
  even when the worker is retried, because a duplicate verify mail is the visible symptom of a double
  enqueue.
- `cargo test -p sixm-central --test account_flow` covers the reset: request → mail → set a new password
  → the old password is rejected and every session of the account is revoked (services.md §6 row 10).
- Mail bodies never contain the password, the password hash or a session token:
  `mail::tests::body_has_only_the_secret` inspects the rendered job payload and the sent body.
- `mail::tests::payload_cleared_on_send` asserts the row's `payload` is empty after a successful send
  (the secret does not sit in `mail_job` afterwards), and `--test account_flow` asserts a reset
  enqueues exactly one `password_changed` mail carrying no secret.
- Reset-request uniformity: `--test account_flow` asserts unknown-address and known-address reset
  requests return byte-identical `202` bodies, and (with M8-009's buckets) an over-limit request
  also returns `202` with no mail enqueued — no existence oracle (services.md §8).
- An already-registered address produces the same `202` and a "this address is already registered" mail
  to the existing account, not to the requester: asserted in `--test account_flow`.
- Provider selection and a sending domain with SPF and DKIM are done and recorded as a comment on this
  issue: `services.md` asks for the choice here (work order step 8), and without a domain nothing sends.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- This issue carries [services.md](../services.md) work order rows 8 (outbox and verification) and 10
  (password reset end to end); row 10 is S and has no home of its own without duplicating the mailer, so
  they are one issue.
- Open question: the reset link has no web page to land on. A mail with a link to the API is unfriendly
  (a browser POST) and a link to a page means a hosted form, which
  [services.md §1](../services.md#1-scope-and-boundaries) puts out of v1. The smallest honest answer is a
  `sixm://`-style deep link into the launcher's reset screen, which is a launcher change and not in this
  issue's scope.
- Open question: provider rate limits and the resulting `429`. The worker retries on `5xx` and network
  errors; a `429` needs `Retry-After` handling or the five attempts burn in seconds.
- The `mail_job` row holds the rendered payload as `jsonb`; the secret goes in the payload, so
  [services.md §10](../services.md#10-data-retention-and-privacy)'s "deleted on use" applies here too
  and M8-016 cleans the row after send.
- Related: [services.md §4](../services.md#4-how-a-game-server-validates-a-player) (flow F1),
  [security.md §9](../security.md#9-compromised-central-service) (mail compromise is in the threat
  model there).
