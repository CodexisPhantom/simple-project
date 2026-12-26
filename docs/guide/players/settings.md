# Settings

Press **Settings** at the left, or Ctrl+4.

## Game

- **Game**: the folder of the game. **Change** to choose another.
- **Layer**: the layer in use. **Change** opens the Layer screen, where you can choose another or **Forget** it.

## Saves

The game can save while you are on a server. So before a start on a server the launcher copies the saves of your layer
into `%LOCALAPPDATA%\SixM\saves`, on Linux `~/.local/state/sixm/saves`. It copies the saves of this game only, not
those of other games that you run with the same layer. It does this when they have changed since the last copy, and
keeps the last ten.

It knows where the saves are for Clancy, VIctory Bogdy, Kelvaroq, Larp More Better and PengVIn, also when you have
moved them in the layer. For another layer the launcher copies none, and says so where you choose the layer, during a start and in
**Settings**: copy your saves yourself.

To go back to a copy, close the game, open **Settings** and press **Put back** next to it. The launcher asks first, and
copies the saves you have now before it puts the old ones in their place. **Open the folder of the copies** shows the
files.

If the launcher cannot find or copy the saves, it says so before the game starts, and you choose.

## Your name as a guest

What you are called on a server that does not know your account. Empty means "Player". 64 letters fit, fewer with
accents or other alphabets.

## Updates

- **Channel**: **Stable** has versions that passed every test. **Beta** has new things first, with rough edges. The
  launcher asks before it switches.
- **Look for updates when the launcher starts**
- **Look for updates now**

See [updates](updates.md).

## Reports

- **Put crash dumps into reports**: a dump holds what was in the memory of the game, which can include names and
  messages.
- **Put the log of the layer into reports**: what your layer printed during the last three starts from SixM, and the
  log that it writes itself.

See [reports](reports.md).

## Installed files

- The installed version of SixM, the mods folder and the page viewer. The page viewer shows the menus that a server
  sends. The launcher downloads it before you first join a server, unless that server says it has no menus. You can
  cancel the download and then **Start anyway**, without it.
- **Remove SixM**: see [removing SixM](updates.md#remove-sixm).

## About

The license of SixM, and **Licenses of other software**.

## Keys

| Keys | What they do |
|---|---|
| Ctrl+1 | Home |
| Ctrl+2 | Servers |
| Ctrl+K | the address field |
| Ctrl+3 | Diagnostics |
| Ctrl+4 | Settings |
| Escape | closes a question |

## The settings file

The settings are in `%LOCALAPPDATA%\SixM\config.toml`. If the launcher says **The settings file cannot be written**,
your changes last until you close it. Check who may write to that folder.

## Next

- [Updates and removing SixM](updates.md)
- [Diagnostics and crash reports](reports.md)
