# Set up the launcher

## You will have

A launcher that knows your layer and your game, with **Where to?** on its Home screen.

## Before you start

The launcher needs to know two things: which layer you use, and where the game is. On the first start, the Home
screen says **Choose your layer**. Press **Set up**.

Start your game through your layer once before you do this.

## Step 1 of 2: your layer

The launcher looks for layers in your program folders, on the desktop and in your downloads. What it finds is under
**Found on this computer**.

- Your layer is in the list: press **Use this one**.
- It is not in the list: press **Choose a folder**, open the folder that holds the program of your layer, and press
  **Use this folder**.
- The launcher asks **Which layer is this?**: the files fit more than one layer. Choose the one you installed.
- A line says **Cannot load SixM**: that layer cannot be used.

[Which layers work](layers.md) says what a start through SixM leaves out.

## Step 2 of 2: the game

Press **Find the game**. Open the folder that holds `game_scarlett_master.exe`. The launcher says **The game is in
this folder.** Press **Use this folder**.

The layer starts this program. SixM never changes or copies it.

## When it worked

The launcher goes back to **Home**. It says **Where to?** with the button **Choose a server**.

## SixM in your layer

SixM itself is a file that your layer loads, `sixm-client.dll`. It goes into the **mods folder** of the layer.

- The Home screen says **Not installed** beside **Client**: press **Install**. The launcher also installs it by
  itself when you connect.
- There is no **Install** button, and Settings says **This launcher was built without an update server**: copy
  `sixm-client.dll` into the mods folder yourself. The **Layer** screen shows which folder that is.

## When it does not work

See [the list of problems](problems.md#setting-up).

## Recap

- You told the launcher which layer you use and where the game is.
- SixM is one file, `sixm-client.dll`, in the mods folder of your layer.
- The layer starts the game. SixM never changes or copies it.

## Next

- [Join a server by its address](join.md)
- [Find a server](find.md)
