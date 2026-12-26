# Install on Linux

The Linux package runs the server as a systemd service, under a user of its own. It needs an x86-64 computer,
systemd, glibc 2.38 or newer and `libstdc++`. It is tried on Ubuntu 24.04.

Everything the server keeps is in `/var/lib/sixm`.

## Build the package

There is no public download yet. Build the package on Ubuntu 24.04. A newer Linux gives a package that may not
start on older ones, and the script then stops.

```bash
sudo apt-get update
sudo apt-get install -y build-essential git curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none
. "$HOME/.cargo/env"
git clone https://github.com/CodexisPhantom/sixm
cd sixm
ops/linux/package.sh
```

The package is `target/linux-package/sixm-server-<version>-x86_64-linux.tar.gz`. Copy it to the server.

## Install

```bash
tar -xzf sixm-server-*-linux.tar.gz
cd sixm-server-*-linux
id -u sixm 2> /dev/null || sudo useradd --system --home-dir /var/lib/sixm --shell /usr/sbin/nologin sixm
sudo install -d -o sixm -g sixm -m 0750 /var/lib/sixm
sudo test -e /var/lib/sixm/config.toml || sudo install -o root -g sixm -m 0640 config.toml server.cfg /var/lib/sixm/
sudo install -m 0755 sixm-server /usr/local/bin/
sudo install -m 0644 sixm-server.service /etc/systemd/system/
sudo systemctl daemon-reload
```

## Socket buffers

The server asks Linux for 7.5 MB for the packets it has not read yet, and for those it has not sent. Linux gives
less unless it is allowed to, and the server then warns at its start. With the usual 200 KB, packets are lost when
many players join at once.

```bash
printf 'net.core.rmem_max = 7500000\nnet.core.wmem_max = 7500000\n' | sudo tee /etc/sysctl.d/90-sixm.conf
sudo sysctl --system
```

## Configure

Two files hold what you decide. [Settings](settings.md) explains `config.toml`, and [resources](resources.md)
explains `server.cfg`.

```bash
sudoedit /var/lib/sixm/config.toml
sudoedit /var/lib/sixm/server.cfg
```

After a change, run `sudo systemctl restart sixm-server`.

[Resources](resources.md) go into `/var/lib/sixm/resources`, and `server.cfg` says which of them start. For a
resource in the folder `phone`:

```bash
sudo mkdir -p /var/lib/sixm/resources
sudo cp -r phone /var/lib/sixm/resources/
sudo chown -R sixm:sixm /var/lib/sixm/resources
```

## Firewall

Open port 30210 for UDP and TCP. [Network and ports](network.md) says why. With `ufw`:

```bash
sudo ufw allow 30210/udp
sudo ufw allow 30210/tcp
```

## Start

```bash
sudo systemctl enable --now sixm-server
systemctl status sixm-server
```

The status says `active (running)`. If it does not, read the [logs](#logs) and
[problems and solutions](problems.md).

## Logs

The journal has what the server prints, with the fingerprint of its key at each start:

```bash
sudo journalctl -u sixm-server -n 100
sudo journalctl -u sixm-server | grep fingerprint
```

The same lines are in `/var/lib/sixm/logs/server/`. A crash leaves a record in `/var/lib/sixm/dumps/`. The empty
files there are starts that did not crash.

## Console

The service has no console, so you cannot type `ban`, `resmon` and the other
[commands](admin.md#console-commands) into it. To use them, run the server by hand for a while. Players have to
join again. Ctrl+C ends it. Then start the service again.

```bash
sudo systemctl stop sixm-server
sudo -u sixm XDG_STATE_HOME=/var/lib sixm-server --config /var/lib/sixm/config.toml
```

## Upgrade

Run the commands of [Install](#install) with the new package, then restart. Your config, key, bans and data stay.
The unit file is replaced, so keep changes of your own to it in a drop-in file.

```bash
sudo systemctl restart sixm-server
```

## Uninstall

```bash
sudo systemctl disable --now sixm-server
sudo rm /etc/systemd/system/sixm-server.service /usr/local/bin/sixm-server
sudo systemctl daemon-reload
```

`/var/lib/sixm` stays, with your key, config, bans and data. The user `sixm`, which owns it, stays too.

## Next

- [Network and ports](network.md)
- [Common changes](common-changes.md)
- [Updates and backups](updates-backups.md)
