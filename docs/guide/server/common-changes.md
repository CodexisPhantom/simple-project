# Common changes

Find what you want to do, and copy the lines. Settings go into the file you start the server with, here
`config.toml`. Resources and rights go into `server.cfg`, in the same folder. Restart the server after a change.

## Name your server

```toml title="config.toml"
[server]
name = "Vice Beach Roleplay"
description = "Serious roleplay."
region = "eu-west"
tags = ["rp", "english"]
```

## Take more players

```toml title="config.toml"
[server]
max_players = 64
```

[How many players fit](monitoring.md#how-many-players-fit) depends on your computer.

## Let many players in from one address

For a school, a LAN party or bots on one computer:

```toml title="config.toml"
[net]
connections_per_minute_per_ip = 100
max_half_open_per_ip = 32
```

## Use another port

```toml title="config.toml"
[net]
bind = "0.0.0.0:30311"
```

Open it for UDP and TCP, and give players the port with your address. `"[::]:30210"` listens on IPv6.

## Only let in players with an account

This needs [central services](using-services.md). Without them nobody can join with this setting.

```toml title="config.toml"
[server]
accounts = "required"

[services]
base_url = "https://services.example"
```

## Choose the time and the weather

```toml title="config.toml"
[environment]
minute_of_day = 1200  # 20:00
weather = 6           # heavy rain
clock_rate = 0.0      # the clock stands still
```

[The numbers of the weathers](settings.md#environment). They have not been seen in the game.

## Say nothing about your server

```toml title="config.toml"
[server]
public_info = false

[services]
enabled = false
```

`public_info` stops the answers of `/info.json`. `enabled = false` sends nothing to central services.

## Find a problem

```toml title="config.toml"
[log]
filter = "debug"
retention_days = 14
```

## Run a resource

Put its folder into `resources/`, then:

```cfg title="server.cfg"
ensure phone
grant phone command.broadcast
```

The `grant` line is only for what the log says is not granted.

## Let some players use a command

```cfg title="server.cfg"
add_ace group.mod command.broadcast allow
add_principal identifier:account:123456 group.mod
```

This needs accounts: [why](admin.md#rights-for-players).

## Give a resource a setting

```cfg title="server.cfg"
set cookbook_minutes 10
```

`setr` in place of `set` lets the players' games read it too.

## Run a server that strangers join

```cfg title="server.cfg"
sv_dev_mode 0
```

From then on only signed resources that you enabled start: [trust a resource](resources.md#trust-a-resource).

## Next

- [All settings](settings.md)
- [Resources](resources.md)
- [Problems and solutions](problems.md)
