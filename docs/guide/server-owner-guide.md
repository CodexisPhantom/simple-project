# Run your own server

Nobody has to be asked, and there is no key to get. Start `sixm-server` with a config file:

```bash
sixm-server --config server.toml
```

Every setting has a default, so an empty file works. The server keeps what is its own beside the config file.
On Linux, the [package](#on-linux) runs it as a service.

## What you decide

```toml
[server]
name = "Vice Beach Roleplay"          # up to 64 characters
description = "Serious roleplay."     # one line, up to 500 bytes
region = "eu-west"                    # any text, up to 16 characters
tags = ["rp", "english"]              # up to 8, of up to 16 characters
max_players = 64                      # any positive number; 32 if you leave it out
accounts = "optional"                 # required, optional or off
public_info = true                    # false: /info.json is off

[net]
bind = "0.0.0.0:30210"
threads = 2                           # carry the connections; the game has one more of its own
```

| `accounts` | Who can join |
|---|---|
| `required` | only players who are signed in with a SixM account |
| `optional` | players with an account are known by it, everybody else by the name they choose |
| `off` | everybody is known by the name they choose |

A name is easily changed. Bans, and rights for one player, only hold for accounts, so choose `required` if you need
them to.

Accounts need `[services] base_url` (see [the server list](#the-server-list)): from there the server learns how to check
them. Without it, `optional` is the same as `off`, and `required` lets nobody in. Until the services have answered once,
players with an account are refused.

The server does not start with a setting that cannot work, such as `max_players = 0`, and says why.

The world has room for 2048 players, cars and other peds together. Nobody can join once it is full, whatever
`max_players` says. In a test with bots an Apple M3 carried 1,024 players, on 0.9 of its cores and with 210 MiB of memory;
the bots ran on the same machine. The game runs on one thread, so a faster core helps more than more cores. Linux and
Windows servers have not been measured yet.

Resources, rights and limits of scripts are in `server.cfg`: see the
[guide for resources](resource-developer-guide.md). A server is in developer mode, which starts unsigned resources,
until `server.cfg` has the line `sv_dev_mode 0`.

`sv_max_threads` is how many coroutines one resource may have alive at once, 4,096 without such a line. A
handler or a thread that waits, with `Wait` or for an answer, is one. A waiting one holds about 2 KiB of the
resource's memory, so `sv_max_memory_mb` is the real bound, and the server warns when the two do not fit. What
finds no room is dropped, and the log says how many, at most every ten seconds.

## Many players behind one address

Players behind one router share an address: a school, a LAN party, or bots that load the server from one
computer. One address is limited, so that a stranger cannot keep the server busy:

```toml
[net]
connections_per_minute_per_ip = 10    # new connections of one address in a minute
max_half_open_per_ip = 8              # of one address in the handshake at the same time
```

Raise the first when more players than that arrive from one address within a minute, and the second when
they arrive at the same moment. Both take any positive number. All addresses together never have more than
`2 x max_players + 16` connections in the handshake, whatever `max_half_open_per_ip` says.

## How players reach it

They type its address into the launcher, such as `play.example.net`. A port other than 30210 goes behind it:
`play.example.net:30311`. Open that port in your firewall for **UDP**, which is the game, and for **TCP**, which is
`/info.json`. Without TCP players can still join; the launcher then cannot show what the server is.

## On Linux

The package `sixm-server-<version>-x86_64-linux.tar.gz` runs the server as a systemd service, under a user of its
own. Its `README.md` says what it needs. Everything the server keeps is in `/var/lib/sixm`.

### Install

```bash
tar -xzf sixm-server-*-linux.tar.gz
cd sixm-server-*-linux
id -u sixm 2> /dev/null || sudo useradd --system --home-dir /var/lib/sixm --shell /usr/sbin/nologin sixm
sudo install -d -o sixm -g sixm -m 0750 /var/lib/sixm
sudo test -e /var/lib/sixm/config.toml || sudo install -o root -g sixm -m 0640 config.toml server.cfg /var/lib/sixm/
sudo install -m 0755 sixm-server /usr/local/bin/
sudo install -m 0644 sixm-server.service /etc/systemd/system/
sudo systemctl daemon-reload
```

### Socket buffers

The server asks Linux for 7.5 MB for the packets it has not read yet, and for those it has not sent. Linux gives
less unless it is allowed to, and the server then warns at its start: with the usual 200 KB, packets are lost when
many players join at once.

```bash
printf 'net.core.rmem_max = 7500000\nnet.core.wmem_max = 7500000\n' | sudo tee /etc/sysctl.d/90-sixm.conf
sudo sysctl --system
```

### Configure

The settings are [above](#what-you-decide); the port is in `[net] bind` and the places in `max_players`. After a change,
`sudo systemctl restart sixm-server`.

```bash
sudoedit /var/lib/sixm/config.toml
sudoedit /var/lib/sixm/server.cfg
```

Resources go into `/var/lib/sixm/resources`, and `server.cfg` says which of them start. For a resource in the folder
`phone`:

```bash
sudo mkdir -p /var/lib/sixm/resources
sudo cp -r phone /var/lib/sixm/resources/
sudo chown -R sixm:sixm /var/lib/sixm/resources
```

### Firewall

Open the port for UDP and TCP, as [above](#how-players-reach-it). With `ufw`:

```bash
sudo ufw allow 30210/udp
sudo ufw allow 30210/tcp
```

### Start

```bash
sudo systemctl enable --now sixm-server
systemctl status sixm-server
```

### Logs

The journal has what the server prints, with the fingerprint of its key at each start:

```bash
sudo journalctl -u sixm-server -n 100
sudo journalctl -u sixm-server | grep fingerprint
```

The same lines are in `/var/lib/sixm/logs/server/`, for 7 days and up to 200 MB (`retention_days` and `max_dir_mb`
in `[log]`). A crash leaves a record in
`/var/lib/sixm/dumps/`; the empty files there are starts that did not crash.

### Console

The service has no console, so `ban`, `resmon` and the other commands cannot be typed into it. To use them, run the
server by hand for a while. Ctrl+C ends it; then start the service again.

```bash
sudo systemctl stop sixm-server
sudo -u sixm XDG_STATE_HOME=/var/lib sixm-server --config /var/lib/sixm/config.toml
```

### Upgrade

Run the commands of [Install](#install) with the new package, then restart. Your config, key, bans and data stay. The
unit file is replaced, so keep changes of your own to it in a drop-in file.

```bash
sudo systemctl restart sixm-server
```

### Uninstall

```bash
sudo systemctl disable --now sixm-server
sudo rm /etc/systemd/system/sixm-server.service /usr/local/bin/sixm-server
sudo systemctl daemon-reload
```

`/var/lib/sixm` stays, with your key, config, bans and data, and so does the user `sixm`, which owns it.

## What it says of itself

`GET http://play.example.net:30210/info.json` answers with this, and any web page may ask for it:

```json
{
  "name": "Vice Beach Roleplay",
  "description": "Serious roleplay.",
  "region": "eu-west",
  "tags": ["rp", "english"],
  "players_online": 31,
  "max_players": 64,
  "accounts": "optional",
  "version": "0.1.0",
  "protocol": 1,
  "game_build": null,
  "server_key": "VZvM..."
}
```

The names and addresses of players are never in it.

To be on the public list of servers on the web, which asks every server for this, see
[`server-list/`](../../server-list/README.md).

## Keep `server-identity.toml`

The server makes this file at its first start. Players know your server by the key in it. Keep a copy, and keep it
secret: whoever has it can pass for your server. If you lose it, the launcher warns your players that this is another
server.

At every start the server prints the fingerprint of the key. Put it on your website, so that players can compare it
when they come for the first time.

## The server list

This is optional, and the server works the same without it:

```toml
[server]
address = "play.example.net:30210"    # where players connect

[services]
base_url = "https://services.example" # the address of the services
```

Leave `address` out to stay off the list. `[services] enabled = false` sends nothing to anybody. The
[rules](../legal/acceptable-use.md) are for the list only.
