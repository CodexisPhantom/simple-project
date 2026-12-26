# Help with the first test in the game

SixM has never been played. Its parts are tested without the game, and an early version of the client was loaded into
the game to read its version. Nobody has joined a server with it yet. This page takes you through that first test, one
small step at a time.

Each step says what you should see. **Stop at the first step that goes wrong** and [send what you have](#send-what-you-found).
A failed step with its files is worth as much as one that works.

Plan about an hour for the steps you do alone, and another one with a friend.

## What you need

- A Windows computer that runs the game, version **1.0.2.1**, through one of the [layers](players/layers.md) that SixM
  knows. Start the game through the layer once without SixM: it has to work before you begin.
- The test folder with these files. Whoever asked you to test gives it to you:

| File | What it is |
|---|---|
| `sixm-launcher.exe` | the launcher |
| `sixm-client.dll` | the part that runs in the game |
| `server\sixm-server.exe` | the server |
| `server\server.toml` | its settings for this test |
| `server\1794606036-7e4cf638cd8febe3.toml` | what the server knows about the game |

- For the last steps: a friend with the same things, on another computer. Both of you need **the same** test folder.

The files are not signed. Windows may say that it does not know them: only go on if the folder came from somebody you
trust.

## Before you start: copy your saves

The game can save by itself while you are on a server, with the server's place, time and weather in it. SixM blocks the
game's saves while you are connected, but nobody has tried that in the game yet: copy the folder with your saves to
another place. [Which layers work](players/layers.md) says which layers keep saves of their own. If
you cannot find the folder, do not go on.

Close programs that draw over the game or change it, and take other mods out of the mods folder. Otherwise nobody can
tell what caused a problem.

## Step 1: the server

Open PowerShell in the folder `server` and run:

```powershell
.\sixm-server.exe --config server.toml
```

**You should see** a line with `server fingerprint` and one with `listening address=0.0.0.0:30210`. Windows may ask
whether the server may use the network: allow it for private networks. Leave the window open.

Then open `http://127.0.0.1:30210/info.json` in a browser. **You should see** the name `First test`.

## Step 2: the launcher

1. Start `sixm-launcher.exe` and [set it up](players/setup.md): your layer, then the folder of the game.
2. Leave `sixm-client.dll` beside the launcher. When you connect, the launcher puts it into the mods folder of your
   layer, and makes that folder if it is not there.

**You should see** **Home** with the button **Choose a server**. **Not installed** beside **Client** is right until the
first start.

## Step 3: into the game, alone

1. In the launcher press Ctrl+K, type `127.0.0.1` and press **Connect**.
2. Wait. The first start can take several minutes.

**You should see** the launcher go through its steps to **You are in**, and `player joined` in the window of the server.
In the game you stand at the place the server chose, not where your save was.

Look at these, for two minutes each, and write down what you see:

| Look at | It should be |
|---|---|
| The ground when you arrive | you stand on it, and do not fall or swim |
| Streets around you | no people and no traffic of the game |
| Clock and sky | 10 in the morning, sunny |
| Walk, run, jump | as always; you are not pulled back |
| The frame rate | about the same as without SixM |
| A car beside you | a parked car, which the server put there |

Get into the car and drive a round. The seats are not measured yet, so for others you may sit in the wrong place.

## Step 4: leave

Quit the game as you always do. **You should see** `client left` in the window of the server, and the launcher come back to
**Home**.

Start the game once **without** SixM, through your layer, and load your save. Police, clock, weather and streets should
be as before. If they are not, put your copy of the saves back.

Do step 3 and 4 again. The second time shows what the first one left behind.

## Step 5: two players

One of you runs the server. The other needs a way to reach it:

- **In the same home:** use the address of the server's computer in your network. `ipconfig` shows it as the IPv4
  address, for example `192.168.1.20`.
- **Over the internet:** open port 30210 for UDP and TCP on the router of the server. [Network and ports](server/network.md)
  says how. Close it again after the test.

The server's computer has to let them in. In a PowerShell window that runs as administrator:

```powershell
New-NetFirewallRule -DisplayName "SixM test" -Direction Inbound -Protocol UDP -LocalPort 30210 -Action Allow
New-NetFirewallRule -DisplayName "SixM test" -Direction Inbound -Protocol TCP -LocalPort 30210 -Action Allow
```

`Remove-NetFirewallRule -DisplayName "SixM test"` takes both away afterwards.

The one with the server joins `127.0.0.1` again, the friend joins the address. Then, one after the other:

1. Do you see each other? All players look the same today.
2. One stands still, the other walks around them, then runs. Is it smooth? Is the place right?
3. One drives past the other.
4. One drives, the other gets in as a passenger.
5. The friend leaves. Does their figure go within a few seconds?
6. The friend comes back.
7. Close the server's window while both are in. What do your games do?

Shooting and hurting each other is not shared between players yet, and there is no chat.

## Send what you found

Do this right after the problem, before you start the game again.

1. In the launcher open **Diagnostics**, press **Prepare a report**, then **Write the zip**. The report can hold a
   crash dump, a picture of the game's memory. [What is in a report](players/reports.md#what-is-in-a-report) says how
   to leave it out.
2. Copy the text from the window of the server.
3. Write down: the number of the step, what you saw instead, your layer and its version, your graphics card, and the
   time it happened.

Give these files only to the person who asked you to test. Do not post them in public.

## When the game does not come up

- [The list of problems](players/problems.md) has every message of the launcher.
- Take `sixm-client.dll` out of the mods folder and start the game through your layer. If it does not come up either,
  the problem is not SixM.
- To find out whether SixM's drawing is the cause, set `SIXM_NO_PRESENT_HOOK` to `1` before you start the launcher,
  from a PowerShell window in its folder, and try again:

```powershell
$env:SIXM_NO_PRESENT_HOOK = "1"
.\sixm-launcher.exe
```

## Take SixM out again

Delete `sixm-client.dll` from the mods folder and the test folder. The launcher keeps its settings and logs in
`%LOCALAPPDATA%\SixM`: delete that folder too when you have sent your report.
