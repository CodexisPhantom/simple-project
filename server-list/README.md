# The public list of servers

A page on GitHub Pages that names the servers anybody can join, updated every 30 minutes. It is not the server list of
the launcher, and no SixM service has a part in it.

## Add your server

Add its address to [`servers.json`](servers.json) with a pull request:

```json
[
  "play.example.net:30210"
]
```

The address is `host:port`, as players type it into the launcher; an IPv6 address stands in brackets. The port has to be
reachable over TCP as well as UDP, and `public_info` has to be on ([server owner guide](../docs/guide/server-owner-guide.md)).
Everything else on the page comes from your server: name, description, region, tags, players, places, whether an account
is needed, and version. To come off the list, remove the line.

## What happens

[`pages.yml`](../.github/workflows/pages.yml) runs `build.py`, which asks each server once for
`GET /info.json`, and publishes the page with the results at `/servers/` of the site, beside the documentation. A server that does not answer as it should is shown as offline,
with the time it was last seen. Visitors of the page send nothing to any game server.

An answer is from a stranger: 5 s for the whole of it, at most 16 KiB, no redirect, only public addresses (checked after
the lookup of the name, and the connection goes to the address that was checked), the same limits on each text as in the
launcher, and everything escaped on the page.

GitHub can start a run late or drop it, and turns scheduled workflows off after 60 days without activity in a public
repository; *Actions → Pages → Enable workflow* turns it on again.

## Turn it on (once, by an owner of the repository)

1. *Settings → Pages → Build and deployment → Source*: **GitHub Actions**.
2. *Settings → Environments → github-pages → Deployment branches and tags*: only `dev`. GitHub sets this up with the
   first step; check it.
3. *Actions → Pages → Run workflow*, on `dev`, or wait for the next run.

Until then every run ends well and does nothing.

## Try it

```sh
python3 server-list/build.py --out /tmp/server-list
python3 -m unittest discover server-list
```
