# Updates and removing SixM

## Updates

The launcher looks for updates when it starts, unless you turn that off in [Settings](settings.md). When you connect
and a newer SixM is there, it installs it first.

The Home screen shows each part with its state: **Up to date**, or a newer version with a button **Update**.

SixM only installs files that its makers signed. If something else arrives, nothing is changed.

Sometimes a new SixM needs a new launcher. The launcher asks **Update the launcher?** and starts again after it.

A launcher without an update server cannot update. Settings says so.

## When it does not work

- **The update server does not answer**: check your connection and try again. You can play with the version you have.
- **Close the game** before an update. Files cannot be replaced while it runs.

## Remove SixM

1. Close the game.
2. Press **Settings**, then **Remove SixM**, and confirm.

This deletes the SixM files from the mods folders and the page viewer, signs you out, and `sixm://` links stop
working. The layer, the game and your settings stay.

To remove the rest, delete `sixm-launcher.exe` and the folder `%LOCALAPPDATA%\SixM`.
