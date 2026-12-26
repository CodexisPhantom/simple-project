# Server lists

Players can always join by your address. A list only helps them find you. There are two.

## The list on the web

This website has a public list of servers, under **Server list**. It asks each server for
[`/info.json`](network.md#what-the-server-says-of-itself) every 30 minutes. To be on it, your server has to be
reachable over TCP, with `public_info = true`. Then add your address with a pull request, as
[`server-list/`](../../../server-list/README.md) says.

The list is published once the owners of the repository have turned it on.

## The list in the launcher

It comes from central services. There are no public ones yet. With your own services:

```toml title="config.toml"
[server]
address = "play.example.net:30210"

[services]
base_url = "https://services.example"
```

`address` is where players connect. Without it, your server is not on the list. `[services] enabled = false` sends
nothing to anybody.

The [rules](../../legal/acceptable-use.md) of that list are about what a server on it may say and do. They are a
draft.
