# Services runbook

What to do when the central services need a person. The decisions are in [services.md §13](services.md#13-operations);
this page is the steps.

Nothing here has been run for real yet: the services are not deployed. The commands were tried on a developer's
computer, and "Not done yet" at the end says what was not.

An administrator asks over HTTPS, with the token in a file that only they can read:

```sh
admin() { curl --fail-with-body --silent --show-error --header @admin.header --json "$2" "https://<services>$1"; }
# admin.header: Authorization: Bearer <token>
```

## Alerts

[`ops/alerts.yml`](../../ops/alerts.yml) has the limits. Set `[services] metrics_bind` to an address that only
Prometheus reaches: `GET /metrics` there asks for no token. Each alert has its page here.

### ServicesDown

The process does not answer. Look at the last lines of its log, then restart it. It starts without a database, so a
start that fails is the config, the port or a key. Running game sessions go on; logins, the browser and joins do not.

### DatabaseDown

`GET /v1/healthz` says 503. The services come back by themselves once the database answers. Look at the disk
first, then at the log of PostgreSQL. If the data is gone: "Backups" below.

### HeartbeatsFail

More than 1 % of the heartbeats fail. A server stays on the list for 90 s, so the browser empties soon. Search the
log for `listing_error`. If the database is slow, look for a long query with `pg_stat_activity`.

### PasswordHashesBusy

More than 50 logins or registrations in five minutes found every core busy. Either somebody guesses passwords or
there are many new players. `account_locked` in the log many times means guessing: block the networks in front of
the services. Otherwise the computer needs more cores.

### MailStuck

A mail has waited for an hour, so nobody can confirm an address or set a new password. Search the log for
`mail_`. It is the key of the provider, its limit, or its outage; see their status page. Mails go out by themselves
later.

### DiskFull

Less than a fifth is free. The log, the folder of the diagnostics reports and the backups grow. Move backups away
first. Reports go by themselves after 30 days.

### BackupOld

No backup for 26 hours. Run `ops/backup.sh` by hand and read what it says.

### SlowAnswers

The slowest hundredth of the heartbeats takes more than 50 ms, or of the pages of the browser more than 100 ms. See
the measurements in [services.md §6](services.md#6-tests): a page reads every listed server, so it is what
grows first.

### PassesFail

Silent servers stay on the list, or old data is not deleted. Search the log for `sweep_error` and
`retention_error`. The second is a promise of the [privacy page](../legal/privacy.md), so do not leave it.

### ServersWaitForReview

Players reported a server, and it has been hidden for 12 hours. Read the reports with
`curl --header @admin.header https://<services>/v1/server-reports`, look at the server, and decide with
`admin /v1/servers/<id>/moderation '{"decision":"clear"}'` or `"delist"`. The rules are in
[acceptable-use.md](../legal/acceptable-use.md).

## An incident

| Severity | What | First message on the status page |
|---|---|---|
| 1 | Nobody can log in or join, data was lost, or a key or data leaked | within an hour |
| 2 | One part does not work, such as mail or reports | the same day |
| 3 | Nobody outside notices | none |

1. One person leads. They write down each step with its time in UTC.
2. Say what players notice, not what broke. Running sessions go on when the services are down: say so.
3. Afterwards write what happened under "Past incidents" below, with the times and what changes.

The status page is [`ops/status/index.html`](../../ops/status/index.html). Proposal: GitHub Pages in a public
repository of its own, because it has nothing in common with the computer of the services. Edit, commit, and it
is there in about a minute.

## A key or a token leaked

**A key that signs sessions and tickets**

1. Make a new key with the next free `kid` ([services.md §3.3](services.md#33-keys-rotation-and-what-is-embedded)),
   put it into the config and **take the old one out at once**. There is no overlap after a leak.
2. Restart the services, then `admin /v1/sessions/revoke-all '{"everybody":true}'`. Everybody logs in again.
3. Release a launcher and a server without the old key. Until a server has the new list of keys, whoever has the
   old key can make tickets for it. It gets the list with its next heartbeat.

**A key that signs licenses.** Steps 1 and 3 are the same. Sessions stay. Every server has to ask for a new
certificate, so tell the operators: `sixm-server --issue-license` with their license key, then a restart. The
fingerprint that players know stays.

**The admin token.** Set another one and restart. Then look at what the old one did, since the first day it may
have been known:

```sql
SELECT id, operator_email, issued_at, revoked_at, revoke_reason FROM license.license
  WHERE issued_at >= '<day>' OR revoked_at >= '<day>' ORDER BY issued_at;
SELECT id, name, moderation, moderated_at FROM listing.server WHERE moderated_at >= '<day>';
```

Revoke the licenses that nobody asked for. The log has a line for each account that was exported
(`account_exported`): if there is one that you did not make, personal data leaked. That is severity 1.

**A release key** is in [release-runbook.md](release-runbook.md).

## Accounts

**End the sessions of one account:** `admin /v1/sessions/revoke-all '{"email":"<address>"}'`.

**Disable an account** that broke the [rules](../legal/acceptable-use.md). There is no route for it:

```sql
UPDATE account.account SET disabled_at = now() WHERE email = '<address>' AND disabled_at IS NULL;
```

Then end its sessions. **After 30 days the account is deleted for good**, as if its owner had asked for it, and the
address can register again. Clear `disabled_at` before that to undo it.

**Somebody asks for their data.** Answer only to the address of the account itself.
`admin /v1/account-exports '{"email":"<address>"}' > export.json` has all of it, without passwords, tokens and
codes. The diagnostics reports in it are only listed; get each file from `/v1/reports/diagnostics/<id>`. Delete
the export once it is sent.

**Somebody asks to be deleted** and cannot log in: disable the account as above. Mails to them and their backups
go within 30 and 14 days.

## Backups

- `ops/backup.sh` once a day, by a timer of the system. That is the RPO of 24 hours.
  It is one `pg_dump`, not a base backup with an archive of the WAL: the RPO needs no more, and one file is easier to
  restore under stress. Change that when a lost day is too much.
- Copy each one to another place, encrypted: it has addresses and hashes of passwords. Keep it there for 14 days as
  well, not longer.
- The folder of the diagnostics reports is not in it. After a restore those reports are listed but gone.
- **The signing keys are not in it, on purpose.** Keep two copies offline, in two places. A restore must not bring a
  retired key back.

**Restore.** Stop the services first.

1. `ops/restore.sh <file> sixm_restored` makes a new database. It ends every session and drops mails that wait, so
   nothing comes back that ended since.
2. Try it: `SIXM_TEST_DATABASE_URL=<url of a second copy> cargo test -p sixm-central --test exit_run`. Use a second
   copy, because the test leaves an account and a revoked license in it.
3. Point `database_url` at it and start the services. Servers come back to the list by themselves.
4. Licenses that were revoked and accounts that were deleted after the backup are back. Go through the log since then
   for `license_revoked` and `account_deleted`, and do it again.

**Drills.** Once every three months, and before the first release: the newest real backup, on another computer.

| Date | Backup | Its age (RPO) | Restore (RTO) | Result |
|---|---|---|---|---|

A rehearsal on 2026-12-23 is not in the table, because its data was made by tests: 53 MB on a developer's computer
took 0.6 s to back up and 0.5 s to restore, and the exit test passed on the result.

## Past incidents

None.

## Not done yet

- A drill with a real backup, and with the diagnostics reports.
- Prometheus and its Alertmanager are not deployed. The rules passed `promtool check rules`; no alert has ever fired. How it
  reaches the phone of the owner is not decided.
- The status page has no address, and the timer for `ops/backup.sh` and the encrypted copy are not set up.
- The pages in [`docs/legal`](../legal/) are drafts. Until the rules are published, do not disable an account over them.
- The launcher has no button to delete an account. `DELETE /v1/account` exists, and until then people have to write.
