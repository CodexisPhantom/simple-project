# Which layers work

SixM does not come with a layer. It recommends none of them: take the one you want. These are the ones the
launcher knows, in the order of the alphabet:

| Layer | What SixM does with it |
|---|---|
| Clancy | Installs and starts it. |
| Kelvaroq | Installs and starts it. |
| larp, larp-amd | Installs and starts them. |
| Larp More Better, 0.9.0 and newer | Installs and starts it. |
| PengVIn, on Linux | Installs and starts it. |
| ReVictory-RDNA3 | Installs and starts it. |
| VIctory Bogdy, engine 3 | Installs and starts it. |
| VIctory, the older releases | Sees them, and cannot load SixM. |

**Clancy, Kelvaroq, Larp More Better, PengVIn and VIctory Bogdy have not been tried.** What the launcher does with them comes from
reading their programs. Nobody has started the game with them through SixM.

On Linux, SixM starts PengVIn, Clancy and VIctory Bogdy ([more below](#on-linux)). Nobody has tried any of the three
with the game.

## PengVIn, on Linux

- SixM starts the PengVIn that you have installed, with the folder of your game. It does not change PengVIn's own
  settings.
- SixM puts a mod of its own into your mods folder of PengVIn, in a folder `sixm`: usually
  `~/.local/share/PengVIn/mods/sixm`, or in the mods folder that you have named in PengVIn. In its `mod.toml`, SixM
  keeps the lines that you have added.
- PengVIn gives the game no network. SixM reaches the server through a small program in the same folder,
  `sixm-net-helper`, for which its `mod.toml` asks for the network (`network = true`). It ends with the game.
- What becomes of the server is told in short messages over the game: connected, not let in and why, or left.
- Pages of server resources (menus, phones) do not show with PengVIn yet. Their scripts run without them.
- If you have switched `sixm` off in PengVIn, a start from SixM switches it on again, and says so. An update does not.
- **Cancel** ends PengVIn and the game it has started.

## What a start through SixM leaves out

Clancy, VIctory Bogdy, Kelvaroq and Larp More Better come with a launcher of their own, or with start scripts. SixM starts the layer's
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

### Larp More Better

- Run its setup first: it makes a `larp.exe` out of your game. Then choose the folder of that `larp.exe` in SixM. An
  older release (0.8 and before) is not found: update it.
- **Kept:** your saves, your settings, and your mods. If its settings file `lmb.toml` cannot be read, SixM does not
  start the game.
- **Left out:** its checks before the game, its copy of your saves, and its folder for shaders, unless its setup has
  prepared them. The first start may prepare the shaders again.
- With **Clean Launch** in its launcher, no mods load there. A start from SixM still loads yours, and SixM. A line
  `LARP_NO_MODS` under `[overrides]` in `lmb.toml` keeps SixM out: remove it.
- It reads the same folder of mods as larp: `%LOCALAPPDATA%\larp\mods`.

## On Linux

On Linux, SixM starts three layers: [PengVIn](#pengvin-on-linux), which is a Linux program, and Clancy and VIctory
Bogdy through Proton, each with its own start script: `linux/run.sh` and `linux/play.sh`. **Nobody has tried any of the
three with the game**, nor the last two with a real Proton. Kelvaroq has no Linux version. SixM finds larp and its
forks, Larp More Better too, and installs nothing into them.

The rest of this section is about Clancy and VIctory Bogdy.

### Before the first start

1. Set the layer up as its package says (`bash linux/setup.sh`). Its start needs umu-launcher and a Proton.
2. Start the game with the layer once, without SixM. That makes its Proton prefix.
3. In SixM, choose the folder of the layer's Linux package.

Until that is done, SixM says what is missing and starts nothing.

### What is where

- SixM puts `sixm-client.dll` into `mods` in the folder of the layer. For VIctory Bogdy with `BOGDY_MODS_DIR` set, it
  goes into that folder. Name it as a Linux path, or as `Z:\...`. A folder on another drive letter is not used.
- What the launcher and the game tell each other is in the layer's Proton prefix, in the folder `AppData\Local\SixM` of
  its Windows user. SixM asks the start script where the prefix is.

### What a start through SixM does

The script does what it does when you run it yourself, so your settings and variables stay: Clancy's
`~/.config/clancy/linux.env`, `PROTONPATH`, and the `CLANCY_` and `BOGDY_` variables. Three things differ:

- SixM does not run the layer's setup, and a `CLANCY_NO_MODS=1` in `linux.env` keeps SixM out without a warning
  before the start.
- What the script prints is not shown. The log of Clancy is in `~/.local/share/clancy/play.log`, those of VIctory Bogdy
  in `~/.local/share/VIctoryBogdy/logs`. A report of SixM does not contain them.
- **The pages that a server shows inside the game do not appear yet.** Under Wine, the browser for them cannot be kept
  shut in safely.

**Cancel** ends the script and every program that came of it, Proton and Wine included. A Wine program that was
already running before is left alone.

## Next

- [Set up the launcher](setup.md)
- [Quick start](quick-start.md)
