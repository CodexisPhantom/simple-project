# Which layers work

SixM does not come with a layer. These are the ones the launcher knows:

| Layer | What SixM does with it |
|---|---|
| Clancy | Installs and starts it. |
| VIctory Bogdy, engine 3 | Installs and starts it. |
| Kelvaroq | Installs and starts it. |
| PengVIn, on Linux | Installs and starts it. |
| larp, larp-amd, ReVictory-RDNA3 | Installs and starts them. |
| VIctory, the older releases | Sees them, and cannot load SixM. |

**Clancy, VIctory Bogdy, Kelvaroq and PengVIn have not been tried.** What the launcher does with them comes from
reading their programs. Nobody has started the game with them through SixM.

On Linux, SixM plays through PengVIn only.

## PengVIn, on Linux

- SixM starts the PengVIn that you have installed, with the folder of your game. It does not change PengVIn's own
  settings.
- SixM puts a mod of its own into your mods folder of PengVIn, in a folder `sixm`: usually
  `~/.local/share/PengVIn/mods/sixm`, or in the mods folder that you have named in PengVIn. In its `mod.toml`, SixM
  keeps the lines that you have added.
- If you have switched `sixm` off in PengVIn, a start from SixM switches it on again, and says so. An update does not.
- **Cancel** during the start closes PengVIn, and the game may still open. Close its window then.

## What a start through SixM leaves out

Clancy, VIctory Bogdy and Kelvaroq come with a launcher of their own, or with start scripts. SixM starts the layer's
program itself, so what that launcher or script adds is not there. To play without SixM, start your layer as you did
before: SixM changes none of its settings.

### Clancy

- **Kept:** your saves and shader cache, also when you have moved them in Clancy's window, the console (Series X or
  Series S) you chose there, and your mods.
- **Left out:** the other options you set in Clancy's window, for example for the picture and for memory. Clancy's
  window writes a log of each start; a start from SixM keeps what Clancy prints, for a [report](reports.md).

### VIctory Bogdy

- **Kept:** your saves and the settings saved beside them, your shader cache, your mods, and a `BOGDY_MODS_DIR` you have
  set yourself.
- **Left out:** everything its start scripts do before the game: their checks, their downloads of missing files, and
  their tuning. The first start may prepare the shaders again. The console is always Series X.
- SixM puts its own file in `%LOCALAPPDATA%\SixM\mods\victory-bogdy`, or in your `BOGDY_MODS_DIR` when you have one.
  Nothing is written into the folder of VIctory Bogdy.

### Kelvaroq

- **Kept:** your saves, your shader cache, the console, your mods and script hooks, for each game as you have set them
  in Kelvaroq's window.
- **Left out:** its graphics profile and NVIDIA settings, the preparation of shaders before the game, the memory budgets,
  the switches that its window adds for a game, and its log of the session.
- Kelvaroq loads only the mods that are switched on. SixM adds itself to your list for its own start, and leaves the
  list in Kelvaroq's window as it is. If that window's settings file cannot be read, SixM does not start the game.
- **Cancel** during the start closes Kelvaroq's command line program, and the game may still open. Close its window then.
