# Updates and backups

## Where things are

The server keeps what is its own in the folder of its config file. That is `/var/lib/sixm` for the Linux package.

| File or folder | What it is | Back it up? |
|---|---|---|
| `config.toml` | your settings | yes |
| `server.cfg` | resources and rights | yes |
| `trust.toml` | enabled resources | yes |
| `server-identity.toml` | the key of your server | yes, and keep it secret |
| `bans.toml` | your bans | yes |
| `resources/` | your resources | yes |
| `kvp/` | what resources have stored, such as money or positions | yes |
| `cache/` | packed resources | no |

Logs and crash records go to the data folder: `/var/lib/sixm` on the Linux package, `%LOCALAPPDATA%\SixM` on
Windows, `~/.local/state/sixm` on Linux otherwise. Without `--config`, the config is there too.

## Keep the key

The server makes `server-identity.toml` at its first start. Players know your server by it. Whoever has it can pass
for your server. If you lose it, the launcher warns your players that this is another server.

At every start the server prints the fingerprint of the key. Put it on your website, so that players can compare it
when they come for the first time.

## Back up

Stop the server, so that no file changes while you copy it:

```bash
sudo systemctl stop sixm-server
sudo sh -c 'umask 077 && tar -czf sixm-backup.tar.gz -C /var/lib sixm'
sudo systemctl start sixm-server
```

The file holds your key, so only `root` can read it. Copy it to another computer and keep it where nobody else can
read it.

To restore it on a new computer, first follow [Install on Linux](install-linux.md#install) up to its firewall step, so
that the user `sixm` is there to own the files. After the restore, [start](install-linux.md#start) the server as that
page says, so that it also starts at boot.

To restore it, stop the server and unpack:

```bash
sudo systemctl stop sixm-server
sudo tar -xzf sixm-backup.tar.gz -C /var/lib
sudo systemctl start sixm-server
```

## Update

1. Read what changed in the sources.
2. Back up.
3. [Upgrade on Linux](install-linux.md#upgrade) or [update on Windows](install-windows.md#update).

Players and server have to speak the same protocol. A player with an older or newer one is refused and told so.

## Next

- [Logs and performance](monitoring.md)
- [Problems and solutions](problems.md)
