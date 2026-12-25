# SixM central services for Linux

`sixm-services` for x86-64 with systemd and PostgreSQL. It needs glibc 2.34 or newer; it is tested on Ubuntu 24.04.

How to install, check, back up, restore and upgrade it: `server-owner-guide.md` in this folder, section
*Central services of your own*. What to do when something is wrong:
<https://github.com/CodexisPhantom/sixm/blob/dev/docs/plan/services-runbook.md>.

## Settings

`/etc/sixm-services/config.toml` lists every setting with what it does; `config.toml` in this folder is the same file
as it is installed. Secrets are in `/etc/sixm-services/secrets.env`:

| Variable | What it is |
|---|---|
| `SIXM_SERVICES_ADMIN_TOKEN` | asks on the admin routes; made by `provision.sh` |
| `SIXM_SERVICES_MAIL_API_KEY` | the key of your mail provider |

A setting can also come from the environment, which beats the file: `SIXM_SERVICES_` and its name in capitals, for
`bind`, `metrics_bind`, `database_url`, `pool_size`, `admin_token_env`, `mail_provider_endpoint`, `mail_from`,
`mail_api_key_env`, `reports_dir`, `request_timeout_ms`, the two `max_..._body_bytes` and the three `argon2_...`; and
`SIXM_LOG`, `SIXM_LOG_DIR` and `SIXM_LOG_CONSOLE` for the log.

## Ports

| Port | Protocol | Direction | What for |
|---|---|---|---|
| 443 | TCP | in | launchers and game servers (HTTPS), and Let's Encrypt, to check that the domain is yours. Port 80 is not used |
| 443 | TCP | out | Let's Encrypt and your mail provider |
| 5432 | TCP | none | PostgreSQL. The services reach it through its socket on this computer; never open it |
| 9100 | TCP | in, private | only with `metrics_bind` set |

## Commands

| Command | What it does |
|---|---|
| `sudo ./provision.sh` | installs or upgrades; keeps config, secrets and database |
| `sudo systemctl enable --now sixm-services sixm-services-backup.timer` | starts the services and the daily backup |
| `sudo systemctl restart sixm-services` | after a change of the config, or an upgrade |
| `systemctl status sixm-services` | whether they run |
| `sudo journalctl -u sixm-services` | the log; also in `/var/lib/sixm-services/sixm/logs/services/` |
| `curl https://<domain>/v1/healthz` | answers 200 when the services and their database work, and 503 without the database |
| `sudo systemctl start sixm-services-backup` | a backup now, into `/var/backups/sixm-services` |
| `/usr/local/lib/sixm-services/restore.sh <dump> <new database>` | restores into a new database; the guide has the whole drill |
| `sixm-services --config <file>` | runs them by hand; `--help` says the same |

The binary has no other commands. Accounts, bans and the server list are looked after over the admin routes, which the
runbook describes.

SixM is source-available and free for non-commercial use: see `LICENSE`. What else is in the program is in
`THIRD_PARTY_LICENSES.txt`.
