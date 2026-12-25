# Look after your services

This page is for you if you [run central services](central-services.md). It is about mail, reports, accounts, keys
and monitoring. The services have not run on a public computer yet, so expect to find rough edges.

The commands use `services.example.net`. Put your domain there. After a change of a file on the computer of the
services, restart them:

```bash
sudo systemctl restart sixm-services
```

## Set up mail

Accounts do not work without mail. A new account gets a code by mail, and nobody can sign in with it before they have
typed the code. A forgotten password needs a mail too.

You need a mail provider that takes mail over HTTPS: a `POST` of a JSON object with `from`, `to`, `subject` and
`text`, with your key as a bearer token. Resend takes mail this way, for one. SMTP does not work. No provider has been
tried with the services yet.

In `/etc/sixm-services/config.toml`, set both:

```toml
mail_provider_endpoint = "https://..."          # where your provider takes mail; https only
mail_from = "SixM <no-reply@example.net>"       # a sender that your provider accepts
```

In `/etc/sixm-services/secrets.env`, set the key of the provider:

```bash
SIXM_SERVICES_MAIL_API_KEY=your-key
```

Restart. The services do not start with a provider and no sender, or no key. Then make an account in a launcher and see that the
code arrives. The log says what happened to each mail:

```bash
sudo journalctl -u sixm-services | grep mail_
```

A mail that fails is tried five times, over more than two hours. A mail that the provider calls wrong (status 400 or
422) is not tried again.

## Get the admin token

Some requests need the admin token. It is in `/etc/sixm-services/secrets.env`, which only root can read. This makes a
file `admin.header` that only you can read, with the line that `curl` sends:

```bash
(umask 077 && sudo sed -n 's/^SIXM_SERVICES_ADMIN_TOKEN=/Authorization: Bearer /p' /etc/sixm-services/secrets.env > admin.header)
```

Then, from that folder:

```bash
curl --header @admin.header https://services.example.net/v1/server-reports
```

You can copy `admin.header` to your own computer and ask from there. Whoever has it can do everything on this page
that has a `curl` command.

The commands with `--json` need curl 7.82 or newer. Ubuntu 22.04 has an older one: write
`--header 'Content-Type: application/json' --data` there instead of `--json`.

## Reported servers

Players with an account can report a server of your list. When 5 different accounts report a server within 7 days, the
services hide it from the list until you decide. The server keeps running, and players can still join by its address.

Read the reports with the command above. It answers with at most 100, hidden servers first, then the oldest. Each has
the `server_id`, the name and address of the server, a category and the text of the player. Look at the server, then
decide:

```bash
curl --header @admin.header --json '{"decision":"clear"}' https://services.example.net/v1/servers/<server_id>/moderation
```

| `decision` | What it does |
|---|---|
| `clear` | the server is on the list again, and the reports so far are done |
| `delist` | the server stays off the list until you clear it |

You can delist a server that nobody has reported. Find its `id` in the database:

```bash
sudo -u sixm-services psql sixm_services -c 'SELECT id, name, address, moderation FROM listing.server'
```

In `moderation`, 0 means fine, 1 hidden by reports and 2 delisted.

Some names are refused from the start, such as `SixM` or `Official Server`. `reserved_names` in `config.toml` replaces
this list with yours.

Say your rules before you act on them. The [rules in this repository](../../legal/acceptable-use.md) are a draft.

## Accounts

End all sessions of one account. The player signs in again:

```bash
curl --header @admin.header --json '{"email":"player@example.net"}' https://services.example.net/v1/sessions/revoke-all
```

To disable an account, there is no request. Change it in the database, then end its sessions:

```bash
sudo -u sixm-services psql sixm_services -c "UPDATE account.account SET disabled_at = now() WHERE email = 'player@example.net' AND disabled_at IS NULL"
```

**A disabled account is deleted for good after 30 days.** Before that, you undo it with `disabled_at = NULL`. This is
also how you give back an account that its owner deleted and wants again. Answer only to the address of the account.

When somebody asks for their data, this gives you all that is kept about them, without passwords, tokens and codes.
Send it only to the address of the account, then delete your copy:

```bash
(umask 077 && curl --header @admin.header --json '{"email":"player@example.net"}' https://services.example.net/v1/account-exports > export.json)
```

## Diagnostics reports

A player can send a diagnostics report from the launcher: a zip file with logs and settings. The launcher shows them a
number. With it, you get the file:

```bash
curl --fail --header @admin.header --output report.zip https://services.example.net/v1/reports/diagnostics/<number>
```

Reports are deleted after 30 days. A crash dump in a report is a picture of the memory of the game, so treat the file
as private.

## The signing key

The key in `/etc/sixm-services/config.toml` signs sessions and join tickets. **Whoever has it can be any player.**
Keep two copies offline, in two places. It is not in the backups.

### Change the key

1. Make a new key:

   ```bash
   od -An -tx1 -N32 /dev/urandom | tr -d ' \n'; echo
   ```

2. Add it to `config.toml`, below the old one, with the next free `kid`. Never use a number again.

   ```toml
   [[services.signing_keys]]
   kid = 3
   secret = "<the new key>"
   ```

3. Restart. The key with the largest `kid` signs from now on, and the old one still checks.
4. After 25 hours or more, remove the old key from the file and restart again.

A game server learns the new key within half a minute. Until then it can refuse players with an account.

### When a key or the token leaked

For a signing key: add a new one and **remove the old one at once**, restart, then end every session:

```bash
curl --header @admin.header --json '{"everybody":true}' https://services.example.net/v1/sessions/revoke-all
```

Everybody signs in again. A game server takes tickets of the old key until it has the new list, which takes about
half a minute while the services answer it.

For the admin token: put a new one into `secrets.env`, for example from the `od` command above, and restart. Then look
for decisions that you did not make (`moderated_at` in `listing.server`) and for `account_exported` lines in the log.
An export that you did not make means that personal data leaked.

## Monitoring

| What | How |
|---|---|
| Is it up? | `curl https://services.example.net/v1/healthz`; status 503 means the database |
| The log | `sudo journalctl -u sixm-services`, and `/var/lib/sixm-services/sixm/logs/services/` |
| Numbers | set `metrics_bind = "127.0.0.1:9100"`, then `GET /metrics` there |

`/metrics` asks for no token, so give it an address that only your own computers reach, never one of the internet.
[`ops/alerts.yml`](../../../ops/alerts.yml) has alert rules for Prometheus, and the
[runbook](../../plan/services-runbook.md#alerts) says what to do for each. No alert has fired yet, and the status page
and the incident plan there are for SixM's own services.

## Your duties

You keep email addresses and hashes of passwords of other people, so you are responsible for them. Tell them what you
keep, keep backups encrypted, and delete what you no longer need. The [privacy draft](../../legal/privacy.md) lists
what the services keep and for how long.
