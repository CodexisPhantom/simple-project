# Your first server

This takes about five minutes once you have the program. Building it the first time takes longer.

## Get the program

There is no public download yet. Build it as [install on Linux](install-linux.md) or
[install on Windows](install-windows.md) says. You then have a program named `sixm-server`.

## Start it

Make an empty folder, go into it and start the server with a config file that does not exist yet:

```bash
mkdir my-server
cd my-server
touch server.toml
sixm-server --config server.toml
```

On Windows, write `New-Item server.toml` instead of `touch server.toml`.

An empty file is a valid config, because [every setting](settings.md) has a default. The server prints a warning
that the game build of clients is not checked, and then lines like these:

```text
server fingerprint: sha256:...
listening address=0.0.0.0:30210
```

The fingerprint names your server's key. It stays the same as long as you keep the file
`server-identity.toml` in the folder.

## See that it answers

In a second terminal on the same computer:

```bash
curl http://127.0.0.1:30210/info.json
```

You see the name `SixM server`, `"players_online":0` and `"max_players":32`.

Press Ctrl+C in the first terminal to stop the server.

## Make it yours

Write this into `server.toml` and start the server again:

```toml
[server]
name = "Vice Beach Roleplay"
description = "Serious roleplay."
max_players = 16
```

`/info.json` now shows your name. Players outside your network cannot reach you yet: see
[network and ports](network.md).
