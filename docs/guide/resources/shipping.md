# Shipping

## You will have

One file that you can give to the owner of a server, signed so that they know it is yours.

## Check and pack

```sh
sixm lint phone
sixm pack phone -o phone.sixm
```

`sixm lint` compares the scripts with the manifest. A typo in the name of an event looks like this, and the exit
code is 1:

```text
server/main.lua:5: error: the manifest declares no net event `phone:recieve`
```

`sixm pack` writes one file, which a server takes in its `resources` folder like a folder. The same files always
give the same bytes.

**Signing.** Outside of developer mode a server starts only packages that are signed. Make a key once, and keep
it to yourself:

```sh
(umask 077; openssl rand -base64 32 > my.key)
sixm sign phone.sixm -k my.key
```

It prints what an operator needs: a line of `[trusted_keys]` for `server.toml`, which says that they trust you, and
an `[[enabled]]` entry for `trust.toml`, which says that they want exactly this version. The entry has the
[digest](../../plan/scripting.md#3-data) of the package, so each new version needs a new one. Without them the
package does not start, and the log says which is missing:

```text
phone 1.2.0 may not start: it is not signed
```

**What happens at a player's side.** At join a client gets the client side of each resource: the manifest, the
client and shared scripts, the files and the page. It compares every file with its hash and all of them with
the signed digest. A downloaded package that fails its hash does not run, nor does what depends on it. The
other resources do. What was checked stays in a cache, so the next join loads only what changed
([the whole way](../../plan/scripting.md#46-sending-client-packages-to-the-client-at-join)).

## Recap

- `sixm pack` writes one file.
- Outside developer mode only signed packages start.
- Each new version has a new digest.

## Next

- [Run resources on a server](../server/resources.md)
- [Tests](testing.md)
