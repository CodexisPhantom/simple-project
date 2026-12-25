# Central services of your own

A server needs none: players join by address. The services add accounts, join tickets and the server list of the
launcher. To run your own you need a computer with a public address, a domain that leads to it, and TCP port 443.
The package `sixm-services-<version>-x86_64-linux.tar.gz` runs them as a systemd service with PostgreSQL on the same
computer. TLS ends in the services themselves, with a certificate from Let's Encrypt that they renew alone; no web
server or proxy stands in front.

## Install the services

```bash
sudo apt-get install -y postgresql
tar -xzf sixm-services-*-linux.tar.gz
cd sixm-services-*-linux
sudo ./provision.sh
```

`provision.sh` makes the user `sixm-services`, a database with a role of the same name that owns it and can do nothing
else, `/etc/sixm-services/config.toml` with a new signing key, `/etc/sixm-services/secrets.env` with a new admin token,
and the units. There is no password of the database: PostgreSQL knows the user of the system. The secrets are in
those two files, which only the services (`config.toml`) and root (`secrets.env`) can read. Keep two offline copies of
the signing key. `config.toml` lists every setting, and the `README.md` of the package the ports and the commands.

Servers and players use your services only when told to. Each game server needs `[services] base_url` with your
address, which also brings it the key that signs join tickets, and each player's launcher needs the same two lines in
its `config.toml`:

```toml
[services]
base_url = "https://services.example.net"
```

[Use central services](using-services.md) says what a server owner and a player set, and what they trust you with.

## Set the domain

Set `domain` to the name that leads to this computer. By that you agree to the terms of Let's Encrypt. To try it first
against their test server, set `acme_directory` as the file says; players do not trust its certificates.

```bash
sudoedit /etc/sixm-services/config.toml
```

## Start the services

```bash
sudo ufw allow 443/tcp
sudo systemctl enable --now sixm-services sixm-services-backup.timer
systemctl status sixm-services
```

## Check the services

The first certificate takes some seconds. The second command shows that it came, or why not.

```bash
curl https://services.example.net/v1/healthz
sudo journalctl -u sixm-services | grep certificate
```

A certificate is renewed 30 days before it ends. A renewal that fails is logged as an error, and as
`certificate_expiring` in the last 7 days; the services try again by themselves.

Then [set up mail](services-operator.md#set-up-mail), because accounts do not work without it.
[Look after your services](services-operator.md) also has reports, accounts, the signing key and monitoring.

## Back up now

A timer makes a backup every day in `/var/backups/sixm-services` and keeps it for 14 days. They hold addresses and
hashes of passwords: copy them to another computer, encrypted, and keep them there no longer than that.

```bash
sudo systemctl start sixm-services-backup
sudo ls -l /var/backups/sixm-services
```

## Restore a backup

This takes the newest backup; name another one in the first line if you want it. It ends every session, so players log
in again. The database that was there is kept as `sixm_services_before`. In the test of this page, in a container with
a database that was almost empty, the restore took about 0.8 seconds. A real database takes longer.

```bash
backup=$(sudo sh -c 'ls -t /var/backups/sixm-services/*.dump | head -n 1')
sudo systemctl stop sixm-services
sudo install -o postgres -m 600 "$backup" /var/lib/postgresql/restore.dump
sudo -u postgres env SIXM_DB_OWNER=sixm-services /usr/local/lib/sixm-services/restore.sh /var/lib/postgresql/restore.dump sixm_restored
sudo rm /var/lib/postgresql/restore.dump
sudo -u postgres psql -c 'ALTER DATABASE sixm_services RENAME TO sixm_services_before' || echo 'there was none'
sudo -u postgres psql -c 'ALTER DATABASE sixm_restored RENAME TO sixm_services'
sudo systemctl start sixm-services
```

## Upgrade the services

With the new package in the folder. Your config, secrets and data stay, and the database is migrated at the start. To
go back, do the same with the package of before: migrations only add, so it works on the newer database, unless the
notes of a release say otherwise.

```bash
tar -xzf sixm-services-*-linux.tar.gz
cd sixm-services-*-linux
sudo ./provision.sh
sudo systemctl restart sixm-services
```
