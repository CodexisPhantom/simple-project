# Ports

| Port | Protocol | Program | What it is | Setting | Who connects |
|---|---|---|---|---|---|
| 30210 | UDP | `sixm-server` | the game | `[net] bind` | players |
| 30210 | TCP | `sixm-server` | `/info.json` | the same | launchers and web pages |
| 30121 | TCP, `127.0.0.1` only | `sixm-server` | resource costs in developer mode | `--resmon` | `sixm resmon` on the same computer |
| 8080 | TCP, `127.0.0.1` | `sixm-services` | the services, unless set otherwise | `bind` | programs on the same computer, for development |
| 443 | TCP | `sixm-services` | HTTPS and the check of the certificate, as the Linux package sets them up | `bind`, `domain` | launchers, game servers, Let's Encrypt |
| 9100 | TCP, private | `sixm-services` | the numbers of the services, only if you set it; 9100 is the example | `metrics_bind` | your own Prometheus |

These are the ports that a program listens on. The database of the services stays on their computer: never open its
port.

Some programs also connect out. A game server with `[services] base_url` connects to the services, over TCP 443. The
services connect to Let's Encrypt and to the mail provider, over TCP 443 too.

The [server owner guide](../server/network.md) says which ports to open.
