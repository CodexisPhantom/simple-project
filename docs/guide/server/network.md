# Network and ports

## You will have

A server that players outside your home can reach, and a way to test that it answers. You need the server of
[your first server](first-server.md).

## Ports

| Port | Protocol | What it is | Open it to the internet? |
|---|---|---|---|
| 30210 | UDP | the game | yes |
| 30210 | TCP | `GET /info.json`, what the server says of itself | yes, or players see less about it |
| 30121 | TCP, only on `127.0.0.1` | resource costs for `sixm resmon`, in developer mode with `--resmon` | no |

`[net] bind` sets the game port. `/info.json` uses the same number.

## Let players reach you

1. Open the port for UDP and TCP in the firewall of the server.
2. At home, your router also has to forward both to the computer of the server. Its manual says how. Some internet
   providers share one public address between customers. Then forwarding cannot work, and you need a rented server.
3. Give players your address, such as `play.example.net`. For a port other than 30210, add it:
   `play.example.net:30311`.
4. Test from a computer outside your network: `curl http://play.example.net:30210/info.json`.

That test only covers TCP. There is no tool that checks the UDP port from outside yet.

A web page can link to your server as `sixm://play.example.net`. The link opens the launcher with that address, and
the player confirms before anything starts.

## Bandwidth

In a test with bots, the server sent about 7,000 to 8,000 bytes per second to each player. With 1,024 players that
is about 64 Mbit/s of upload. [Logs and performance](monitoring.md#how-many-players-fit) says how it was measured.

## Many players behind one address

Players behind one router share an address: a school, a LAN party, or bots that load the server from one computer.
One address is limited, so that a stranger cannot keep the server busy:

```toml title="server.toml"
[net]
connections_per_minute_per_ip = 10
max_half_open_per_ip = 8
```

Raise the first when more players than that arrive from one address within a minute. Raise the second when they
arrive at the same moment. All addresses together never have more than `2 x max_players + 16` connections that are
still joining, whatever `max_half_open_per_ip` says.

## What the server says of itself

`GET /info.json` answers anybody, and a web page may ask for it:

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
  "server_key": "VZvM...",
  "pages": false
}
```

`pages` is true when an installed resource has a page (`ui_page`), started or not. A launcher without the page viewer
downloads it before a player joins, unless this says false. A resource added while the server runs counts from the
next `ensure`, `start`, `stop` or `restart`.

The names and addresses of players are never in it. `[server] public_info = false` turns it off.

## Recap

- The game uses one port, 30210 unless you change it, with UDP and TCP.
- `curl` from outside tests TCP only.
- `/info.json` tells your server's name and how full it is, never who is on it.

## Next

- [Server lists](server-lists.md)
- [Problems and solutions](problems.md)
