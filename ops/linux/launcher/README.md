# SixM Launcher for Linux

For one user, without root. Extract the archive, then:

```sh
./install.sh
```

The launcher is then in the menu of your desktop and at `~/.local/bin/sixm-launcher`. From its first
start on it opens `sixm://` links. It updates itself; there is nothing to download again.

It needs an x86_64 desktop with X11 or XWayland, `xdg-utils`, and these libraries, which desktops
have already (the names are those of Debian and Ubuntu):
`libx11-6 libx11-xcb1 libxcursor1 libxi6 libxrandr2 libxkbcommon-x11-0 libfontconfig1`.

On Linux, SixM plays through PengVIn 0.3.2 only: install PengVIn first. Nobody has tried it with the game yet.
Clancy and VIctory Bogdy are seen and not started.

## Uninstall

In the launcher choose *Remove SixM* first, which takes its files out of the layer. Then run:

```sh
./uninstall.sh
```

It removes the program, the menu entry, the handler of `sixm://` links and your sign-in. It asks
whether to delete the settings and logs in `~/.local/state/sixm` as well; `--keep-data` and
`--delete-data` answer without a question. If a game server of yours keeps its data in that folder, the
folder stays.

## When it cannot update itself

The launcher only replaces a program in a folder of your own. Where a package manager or an
administrator has put it elsewhere, it says so and names the command, if it knows one.

SixM is source-available and free for non-commercial use: see `LICENSE`. What else is in the program
is in `THIRD_PARTY_LICENSES.txt`; the install keeps a copy in `~/.local/share/sixm`.
