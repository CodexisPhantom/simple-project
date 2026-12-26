# Join a server by its address

You need the address of the server. The people who run it give it to you. It looks like `play.example.net` or
`192.0.2.10:30210`. The number after the colon is the **port**. Without one, the launcher uses 30210.

1. Press **Servers**. If you see the list of servers, press **Your servers**. Or press Ctrl+K.
2. Type the address. The launcher asks the server what it is, and shows its answer: see
   [before you connect](trust.md).
3. Press **Connect**.

## A link from a web page

A page can have a link like `sixm://play.example.net`. When you press it, the launcher asks **A link wants to
connect you**. It does nothing until you press **Connect**. Press it only if you know the server.

## What happens then

The launcher shows the way, step by step:

1. **Check the files**
2. **Start** your layer
3. **Load SixM**
4. **Start the game**. The first start after an update takes several minutes.
5. **Join the server**
6. **You are in**

**Cancel** stops it. When you are on a server and choose another, the launcher asks to close the game and start it
again.

## The world on a server

On a server, the streets are empty: SixM holds off the game's own people, traffic and police, and no setting of the
server or of yours changes that. SixM also sets the server's time and weather. When you leave, the police, the clock and
the weather are the game's own again.

When a server puts you far from where you are, as at the join, SixM holds you in place until the ground there is
loaded, 30 seconds at most. This was not tried in the game yet.

The game can still save by itself while you are on a server, with the server's time and weather in it, and its story
can still start. None of this was tried in the game yet. The launcher [copies your saves](settings.md#saves) before a
start, for the layers it knows that about; for another one, **make a copy of your saves before you join a server**.

## Your name as a guest

Without a name you are called "Player". To choose one, open [Settings](settings.md) and write it under **Your name as
a guest**. A server that knows your account does not use this name.

## When a menu keeps your keyboard

A server can show menus over the game, and a menu can take your keyboard and mouse. Hold Escape for 2 seconds to
give them back to the game. A short press of Escape goes to the menu. Going to another program gives them back too.
Menus of servers were not tried in the game yet.

## When it does not work

See [the list of problems](problems.md#connecting).
