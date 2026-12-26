# Settings files

The data folder is `%LOCALAPPDATA%\SixM` on Windows. On Linux it is `$XDG_STATE_HOME/sixm`, or
`~/.local/state/sixm` without that variable.

| File | Where | Read by | What it holds |
|---|---|---|---|
| `config.toml` | the server's folder | `sixm-server` | [server settings](../server/settings.md) |
| `server.cfg` | beside it | `sixm-server` | [resources and rights](../server/settings.md#servercfg) |
| `trust.toml` | beside it | `sixm-server` | [enabled resources](../server/resources.md#trust-a-resource) |
| `bans.toml` | beside it | `sixm-server` | the ban list; the server writes it |
| `server-identity.toml` | beside it | `sixm-server` | the [key of the server](../server/updates-backups.md#keep-the-key); the server writes it |
| `config.toml` | `/etc/sixm-services/` with the Linux package, else the data folder | `sixm-services` | [central services](../server/central-services.md); the file of the package lists every setting |
| `secrets.env` | beside it | the service unit of the services | the [admin token](../server/services-operator.md#get-the-admin-token) and the key of the mail provider |
| `resource.toml` | in a resource | `sixm`, `sixm-server` | the [manifest](../../plan/scripting.md#8-the-manifest) |
| `config.toml` | the data folder of a player | launcher and game | see below |

## On a player's computer

The launcher writes its own settings. You change them in its [Settings screen](../players/settings.md). Two entries
you may write by hand:

```toml title="config.toml"
[client]
name = "Ann"    # the name on servers without accounts, "Player" by default

[services]
base_url = "https://services.example"    # central services of your own or of somebody else
```
