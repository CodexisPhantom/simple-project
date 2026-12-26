# Common changes

Find what you want to do, and copy the lines. They go into `server.toml`, the file you start the
server with. A table such as `[server]` is there once: if your file has it, add the lines to it. Restart the server
after a change.

## Name your server

```toml title="server.toml"
[server]
name = "Vice Beach Roleplay"
description = "Serious roleplay."
region = "eu-west"
tags = ["rp", "english"]
```

## Take more players

```toml title="server.toml"
[server]
max_players = 64
```

[How many players fit](monitoring.md#how-many-players-fit) depends on your computer.

## Let many players in from one address

For a school, a LAN party or bots on one computer:

```toml title="server.toml"
[net]
connections_per_minute_per_ip = 100
max_half_open_per_ip = 32
```

## Use another port

```toml title="server.toml"
[net]
bind = "0.0.0.0:30311"
```

Open it for UDP and TCP, and give players the port with your address. `"[::]:30210"` listens on IPv6.

## Only let in players with an account

This needs [central services](using-services.md). Without them nobody can join with this setting.

```toml title="server.toml"
[server]
accounts = "required"

[services]
base_url = "https://services.example"
```

## Choose the time and the weather

```toml title="server.toml"
[environment]
minute_of_day = 1200  # 20:00
weather = 6           # heavy rain
clock_rate = 0.0      # the clock stands still
```

[The numbers of the weathers](settings.md#environment). They have not been seen in the game.

## Say nothing about your server

```toml title="server.toml"
[server]
public_info = false

[services]
enabled = false
```

`public_info` stops the answers of `/info.json`. `enabled = false` sends nothing to central services.

## Find a problem

```toml title="server.toml"
[log]
filter = "debug"
retention_days = 14
```

## Run a resource

Put its folder into `resources/`, then:

```toml title="server.toml"
[resources]
start = ["phone"]

[capabilities.phone]
grant = ["command.broadcast"]
```

The `grant` is only for what the log says is not granted.

## Let some players use a command

```toml title="server.toml"
[rights."group.mod"]
allow = ["command.broadcast"]

[groups]
mod = ["identifier:account:123456"]
```

This needs accounts: [why](admin.md#rights-for-players).

## Run a server that strangers join

```toml title="server.toml"
[resources]
dev_mode = false
```

From then on only signed resources that you enabled start: [trust a resource](resources.md#trust-a-resource).

## Next

- [All settings](settings.md)
- [Resources](resources.md)
- [Problems and solutions](problems.md)
