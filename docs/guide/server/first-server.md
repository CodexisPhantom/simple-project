# Your first server

## You will have

A server with a name of your choice that runs on your computer and answers when you ask it. You need no
account, no key and nobody's permission.

## 1. Get the program

There is no public download yet. Build it as [install on Linux](install-linux.md) or
[install on Windows](install-windows.md) says. You then have a program named `sixm-server`.

## 2. Start it

Make an empty folder, go into it, make an empty config file and start the server with it. Put the program into the
folder, or add the folder of the program to your `PATH`.

**Linux**

```bash
mkdir my-server
cd my-server
touch server.toml
sixm-server --config server.toml
```

**Windows**

```powershell
mkdir my-server
cd my-server
New-Item server.toml
sixm-server --config server.toml
```

An empty file is a valid config, because [every setting](settings.md) has a default. The server prints a warning
that the game build of clients is not checked, and then lines like these:

```text
server fingerprint: sha256:...
listening address=0.0.0.0:30210
```

The fingerprint names your server's key. It stays the same as long as you keep the file
`server-identity.toml` in the folder.

## 3. See that it answers

In a second terminal on the same computer:

**Linux**

```bash
curl http://127.0.0.1:30210/info.json
```

**Windows**

```powershell
curl.exe http://127.0.0.1:30210/info.json
```

You see the name `My server`, `"players_online":0` and `"max_players":32`.

Press Ctrl+C in the first terminal to stop the server.

## 4. Make it yours

Write this into `server.toml` and start the server again:

```toml title="server.toml"
[server]
name = "Vice Beach Roleplay"
description = "Serious roleplay."
max_players = 16
```

`/info.json` now shows your name. Players outside your network cannot reach you yet: see
[network and ports](network.md).

## Recap

- `sixm-server` starts with an empty config file, because every setting has a default.
- `/info.json` shows that it answers, and what it says about itself.
- Your settings are in `server.toml`. Players outside your network cannot reach the server yet.

## Next

- [Common changes](common-changes.md): the lines for what most owners change.
- [Resources](resources.md): add a chat or a game mode.
- [Network and ports](network.md)
