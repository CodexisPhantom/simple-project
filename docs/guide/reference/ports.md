# Ports

| Port | Protocol | Program | What it is | Setting |
|---|---|---|---|---|
| 30210 | UDP | `sixm-server` | the game | `[net] bind` |
| 30210 | TCP | `sixm-server` | `/info.json` | the same |
| 30121 | TCP, `127.0.0.1` only | `sixm-server` | resource costs in developer mode | `--resmon` |
| 8080 | TCP, `127.0.0.1` | `sixm-services` | the services, unless set otherwise | `bind` |
| 443 | TCP | `sixm-services` | HTTPS and the check of the certificate, as the Linux package sets them up | `bind`, `domain` |

The [server owner guide](../server/network.md) says which ports to open.
