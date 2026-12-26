# Resources

## You will have

A resource that runs on your server and, before strangers join, one that starts only when somebody you trust
signed it.

## What a resource is

A resource is a folder, or a `.sixm` file, with scripts and a `resource.toml` that describes it. It runs on your
server, and often also on each player's computer. Who writes one reads the
[resource developer guide](../resource-developer-guide.md).

## Install one

1. Put the folder or the `.sixm` file into `resources`, in the folder of your config. On the Linux package that is
   `/var/lib/sixm/resources`: [the commands](install-linux.md#configure).

2. Add its name to the resources that start, in `server.toml`:

```toml title="server.toml"
[resources]
start = ["phone"]
```

3. Restart the server. The log says that the resource started, or why not.

## Developer mode

Without `dev_mode = false` in `[resources]` of `server.toml`, the server is in developer mode. It starts resources that are not signed, gives them
most of what they ask for, and starts a resource again when you save one of its files. It is for your own tests.

**For a server that strangers join, write `dev_mode = false`.**

## Trust a resource

With `dev_mode = false`, a resource starts only when both of these are true:

- its publisher signed it, and you trust the publisher's key, and
- you enabled exactly this version, with its digest (a fingerprint of its files).

The publisher gives you two pieces. A line for `server.toml`:

```toml title="server.toml"
[trusted_keys]
"<key-id>" = "<key>"
```

and an entry for `trust.toml`, a file beside `server.toml`:

```toml title="trust.toml"
[[enabled]]
name = "phone"
version = "1.2.0"
key_id = "<key-id>"
digest = "sha256:<64 characters>"
```

```mermaid
flowchart TB
  accTitle: When a signed resource starts
  accDescr: The publisher signs the resource and gives you two pieces. A resource starts only if a key you trust signed it and you enabled its exact digest. Otherwise it does not start and the log says why.
  signed["The publisher signs<br/>the resource"] --> yours["You add their key to server.toml<br/>and this version to trust.toml"]
  yours --> check{"Both there,<br/>and they match?"}
  check -->|yes| starts["It starts"]
  check -->|no| stays["It does not start,<br/>the log says why"]
```

A signature says who made a resource. It does not say that the resource is safe. Only trust publishers you know, and
read the code if you can: it is plain text.

To take a publisher's trust away, remove their line from `[trusted_keys]`. You can also write them into `trust.toml`:

```toml title="trust.toml"
[[publisher]]
key_id = "<key-id>"
public_key = "<key>"
revoked = true
```

## Rights of a resource

A resource asks for rights, called capabilities, in its `resource.toml`. Some are given when it asks. For others the
server does not start it, and the log has the lines to add:

```text
`phone` may not start: not granted: command.broadcast. server.toml can allow it:
[capabilities.phone]
grant = ["command.broadcast"]
```

Read what you grant. For example `players.ban` lets the resource ban players. The
[full list](../../plan/scripting.md#5-capabilities) says what each one allows.

## Update one

Replace the folder or file. With `dev_mode = false`, a new version needs a new `[[enabled]]` entry with its new digest.
Then restart the server, or type `restart <resource>` in the [console](admin.md#console-commands).

## Limits

| Limit | Value |
|---|---|
| one file | 32 MiB |
| one resource | 64 MiB |
| files in one resource | 512 |
| all resources of a server | 256 MiB |

Players download the client part of each resource when they join. Their computer keeps it, so the next join loads
only what changed.

## Recap

- A resource is a folder or a `.sixm` file in `resources`, and one line of your settings starts it.
- For a server that strangers join, turn developer mode off.
- A signature says who made a resource, not that it is safe.

## Next

- [Bans and administration](admin.md)
- [Make resources of your own](../resource-developer-guide.md)
