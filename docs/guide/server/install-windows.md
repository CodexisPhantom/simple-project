# Install on Windows

There is no installer and no Windows service. You build the program and run it in a window. The server stops when
you close the window.

## Build it

1. Install the [Build Tools for Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/), with
   "Desktop development with C++".
2. Install Rust with [rustup](https://rustup.rs).
3. Install [Git](https://git-scm.com).
4. In a new PowerShell window:

```powershell
git clone https://github.com/CodexisPhantom/sixm
cd sixm
cargo build --release -p sixm-server
```

The program is `target\release\sixm-server.exe`.

## Run it

Make a folder for your server, copy the program into it, and start it:

```powershell
mkdir C:\sixm-server
copy target\release\sixm-server.exe C:\sixm-server\
cd C:\sixm-server
New-Item config.toml
.\sixm-server.exe --config config.toml
```

The server keeps its key, its bans and its resources in that folder. [Settings](settings.md) says what to write
into `config.toml`. Ctrl+C stops the server.

Without `--config`, the server reads `%LOCALAPPDATA%\SixM\config.toml`.

## Open the firewall

In a PowerShell window that runs as administrator:

```powershell
New-NetFirewallRule -DisplayName "SixM game" -Direction Inbound -Protocol UDP -LocalPort 30210 -Action Allow
New-NetFirewallRule -DisplayName "SixM info" -Direction Inbound -Protocol TCP -LocalPort 30210 -Action Allow
```

[Network and ports](network.md) says why there are two.

## Update

Stop the server, then:

```powershell
cd sixm
git pull
cargo build --release -p sixm-server
copy target\release\sixm-server.exe C:\sixm-server\
```

Start it again. [Updates and backups](updates-backups.md) says what to copy first.

## Next

- [Network and ports](network.md)
- [Common changes](common-changes.md)
