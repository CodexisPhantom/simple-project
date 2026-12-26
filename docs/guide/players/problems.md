# When something is wrong

The launcher says what is wrong, why, and what to do. **Copy** puts the message on the clipboard, so that you can
send it to somebody who helps you. This page lists the messages.

## Setting up

| The launcher says | Why | What to do |
|---|---|---|
| No layer in that folder | The folder has no program of a layer that SixM knows. | Open the folder that holds the program of your layer. |
| Choose a layer first | No layer is chosen. | [Set up](setup.md) the launcher. |
| (your layer) cannot load SixM | This layer has no mods folder. | Use [a layer that works](layers.md). |
| This is not the Linux release of (your layer) | On Linux: the folder has no start script of the layer. | Choose the folder of its Linux package. |
| (your layer) has no Linux version | On Linux: the layer runs on Windows only. | Use another layer, or play on Windows. |
| umu-launcher is not installed | On Linux: the layer's start needs `umu-run`. | Install umu-launcher. |
| The layer is not set up yet | On Linux: the layer's script misses something, or has no Proton prefix yet. | Read the details, run its setup, and [start it once](layers.md#on-linux). |
| The game is not where it should be | The game was moved or removed. | Choose its folder again in Settings. |
| Your settings cannot be saved | The system does not let the launcher write its file. | Check who may write to `%LOCALAPPDATA%\SixM`, on Linux to `~/.local/state/sixm`. |

## Starting the game

| The launcher says | Why | What to do |
|---|---|---|
| SixM is not installed in this layer | `sixm-client.dll` is not in the mods folder. With PengVIn, the mod in the folder `sixm` is not there. | Press **Install** on Home, or copy the file into the folder shown. |
| (your layer) is still running | A second game cannot start, and files cannot be replaced, while it runs. | Close it, then try again. |
| Another copy of SixM is in the way | The layer would load an older copy first. | Remove that copy in [Diagnostics](reports.md). |
| Your saves were not copied | The launcher did not find the saves of the game, or could not copy them. The reason is shown. | Try again. **Start anyway** plays without a new [copy](settings.md#saves). |
| The saves were not put back | The game runs, or the folder could not be written. | Close the game, then try again. |
| Mods are switched off | A system variable tells the layer to load no mods. | Remove the variable that is named, and start the launcher again. **Start anyway** runs the game without SixM. |
| The mods folder cannot be written | The system does not let the launcher write there. | Check who may write to the folder. |
| (your layer) did not start | The system could not run the program. | Start the layer once by hand and read what it says. |
| SixM did not load | The layer ran without loading SixM. | Press **Export a report** and send it to whoever helps you. |
| PengVIn ran without SixM | Its mod was not loaded, or could not read which server to go to. | In PengVIn, check that mods are on, that `sixm` is one of them, and that its mods folder is the one shown. Then start again from the launcher. |
| PengVIn took too long to start | The address of a start counts for two minutes, and the mod was loaded later. | Close the game, then start again from the launcher. |
| A file of yours cannot be read | SixM leaves the file as it is, and does not start on it. | Repair or remove the file shown, then try again. |
| The game did not come up | SixM waited, but the layer never opened the game. | Export a report. |
| The game closed on the way | It ended before it reached the server. | Start again. If it closes again, export a report. |
| This version of the game is not supported | SixM only starts on versions of the game it was measured on. | Wait for an update of SixM, or use a supported version. |
| The game runs another version of SixM | The running game has an older copy. | Close the game and start it from the launcher. |
| The game loaded another copy of SixM, or SixM was loaded twice | More than one copy is in the mods folders. | Remove the copies you do not want in [Diagnostics](reports.md). |
| The launcher cannot see whether the game runs | Windows did not give the list of programs. | Close the game and try again. If it stays, restart the computer. |

## Connecting

| The launcher says | Why | What to do |
|---|---|---|
| That is not a server address | An address is a name or an IP address, maybe with a port. | Check it with whoever gave it to you. |
| No connection to (server) | The server does not answer, or the connection broke. The details are below. | Close the game. Check the address and your internet connection, then try again. |
| (server) refused the connection | The server gave a reason, shown below. | Try again, or ask the people who run it. |
| (server) is not the server you know | Its key changed. | See [the key of a server](trust.md#when-the-key-is-different). |
| (server) is not the server on the list | Another server answers at this address. | Choose another server. |
| Sign in to go to (server) | It only takes players with an account. | [Sign in](account.md). |
| You cannot go to (server) right now | The SixM services gave no ticket, which this server needs. | Check your connection and try again. |
| You can only go to (server) as a guest right now | The services do not confirm your account. | Press **Go as a guest**, or try again later. |

## Updates and pages

| The launcher says | Why | What to do |
|---|---|---|
| There is no SixM client for this | The update server offers none for your layer. Nothing was downloaded or changed. | Try again later, or use another [layer](layers.md). |
| The update server does not answer | Your computer did not reach it. | Check your connection. |
| The update was not installed | What arrived is not what SixM signed. | Try again later. If it stays, send the message to whoever helps you. |
| This launcher is too old | The newest SixM needs a newer launcher. | Download the new launcher from where you got this one. |
| The launcher was not updated | The new one could not take the place of the old one. | Try again. |
| The page viewer is not there | The part that shows the menus of a server was not installed: the download failed, or you cancelled it. | Try again later. **Start anyway** plays without it; a server that needs its menus may not work. |
| The report could not be written | The system did not let the launcher write the file. | Free some space on the disk. |
| The report was not sent | The SixM services did not take it. The file is still on your computer. | Try again later. |
