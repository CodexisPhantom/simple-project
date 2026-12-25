#!/usr/bin/env python3
"""Makes the page of the public server list: asks every server of servers.json what it is, and writes
the page and results.json into a folder (.github/workflows/pages.yml).

The answers come from strangers. They get a time limit and a size limit, no redirect is followed, only
public addresses are asked, and every text is escaped on the page.
"""

import argparse
import concurrent.futures
import datetime
import html
import ipaddress
import json
import os
import pathlib
import re
import shutil
import socket
import sys
import threading
import time
import unicodedata

HERE = pathlib.Path(__file__).parent
FONTS = HERE.parent / "apps/launcher/ui/fonts"

# Seconds for one server, from the lookup of its name to the last byte.
TIME_LIMIT = 5.0
# The largest answer, as the launcher takes it, and what its headers may have on top.
MAX_BODY = 16 * 1024
MAX_HEAD = 4 * 1024
ADDRESS = re.compile(r"(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]{1,253}):([0-9]{1,5})")
# Azure, which the runners of GitHub are in, has a service of the machine's host at a public address.
NOT_PUBLIC = [ipaddress.ip_network("168.63.129.16/32")]
# Of IPv6 only the global unicast addresses, without those that stand for another address.
GLOBAL_V6 = ipaddress.ip_network("2000::/3")
SPECIAL_V6 = [ipaddress.ip_network(it) for it in ("2001::/23", "2001:db8::/32", "2002::/16", "3fff::/20")]


def split(address):
    """The host and the port of `host:port`, or None."""
    found = ADDRESS.fullmatch(address) if isinstance(address, str) else None
    if not found or not 0 < int(found[2]) <= 65535:
        return None
    return found[1].strip("[]"), int(found[2])


def is_public(address):
    """Whether this is an address of the internet, and not of a machine or a network of ours."""
    ip = ipaddress.ip_address(address)
    if not ip.is_global or ip.is_multicast or any(ip in net for net in NOT_PUBLIC):
        return False
    if ip.version == 6:
        return ip in GLOBAL_V6 and not any(ip in net for net in SPECIAL_V6)
    return not ip.is_reserved


def resolve(host, port, seconds):
    """The addresses of a name. The system gives no time limit for that, so another thread waits."""
    found = []

    def look():
        try:
            found.extend(it[4][0] for it in socket.getaddrinfo(host, port, type=socket.SOCK_STREAM))
        except (OSError, UnicodeError):
            pass

    thread = threading.Thread(target=look, daemon=True)
    thread.start()
    thread.join(seconds)
    return list(dict.fromkeys(found))


def body_of(answer, ended):
    """The body of an HTTP answer, or None while it is not complete."""
    head, found, body = answer.partition(b"\r\n\r\n")
    if not found:
        if ended or len(answer) > MAX_HEAD:
            raise ValueError("no headers")
        return None
    lines = head.split(b"\r\n")
    # A redirect is an answer like any other that is not 200: it is not followed.
    if not re.match(rb"HTTP/1\.[01] 200( |$)", lines[0]):
        raise ValueError("not 200")
    length = None
    for line in lines[1:]:
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            length = int(value)
    if len(body) > MAX_BODY or (length is not None and not 0 <= length <= MAX_BODY):
        raise ValueError("too long")
    if length is not None and len(body) >= length:
        return body[:length]
    if ended:
        if length is not None:
            raise ValueError("cut off")
        return body
    return None


def fetch(address, allowed=is_public):
    """What `GET /info.json` of the server at `address` answers, as bytes."""
    deadline = time.monotonic() + TIME_LIMIT
    host, port = split(address)
    addresses = resolve(host, port, TIME_LIMIT)
    # One private address is enough to refuse the name, and the connection goes to an address that
    # was checked here, so a second lookup cannot give another one.
    if not addresses or not all(allowed(it) for it in addresses):
        raise ValueError("no public address")

    def left():
        seconds = deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("too slow")
        return seconds

    failed = None
    for ip in addresses:
        family = socket.AF_INET6 if ":" in ip else socket.AF_INET
        with socket.socket(family, socket.SOCK_STREAM) as connection:
            try:
                connection.settimeout(left())
                connection.connect((ip, port))
            except OSError as error:
                failed = error
                continue
            # HTTP/1.0, so that the body does not come in chunks.
            request = f"GET /info.json HTTP/1.0\r\nHost: {address}\r\nUser-Agent: sixm-server-list\r\n\r\n"
            connection.settimeout(left())
            connection.sendall(request.encode("ascii"))
            answer = b""
            while True:
                connection.settimeout(left())
                read = connection.recv(4096)
                answer += read
                body = body_of(answer, ended=not read)
                if body is not None:
                    return body
    raise failed


def is_line(text, fewest, most):
    """Whether this is a text to show on one line, of `fewest` to `most` characters."""
    return (
        isinstance(text, str)
        and fewest <= len(text.strip())
        and len(text) <= most
        # No control characters, line breaks, or halves of characters, which no page can hold.
        and not any(unicodedata.category(it) in ("Cc", "Cs", "Zl", "Zp") for it in text)
    )


def is_count(value):
    return type(value) is int and 0 <= value <= 0xFFFF


def checked(info):
    """The fields of an answer that the page shows, if all of them are as a server would send them."""
    # The same limits as `ServerInfo::problem` has (crates/core/security/src/services/info.rs).
    good = (
        isinstance(info, dict)
        and is_line(info.get("name"), 1, 64)
        and is_line(info.get("description"), 0, 500)
        and len(info["description"].encode()) <= 500
        and is_line(info.get("region"), 1, 16)
        and isinstance(info.get("tags"), list)
        and len(info["tags"]) <= 8
        and all(is_line(it, 1, 16) for it in info["tags"])
        and is_count(info.get("players_online"))
        and is_count(info.get("max_players"))
        and info["max_players"] >= 1
        and info.get("accounts") in ("required", "optional", "off")
        and is_line(info.get("version"), 1, 32)
    )
    fields = ("name", "description", "region", "tags", "players_online", "max_players", "accounts", "version")
    return {it: info[it] for it in fields} if good else None


def ask(address, allowed=is_public):
    """What the server at `address` says of itself, or None."""
    try:
        return checked(json.loads(fetch(address, allowed)))
    # Whatever a stranger makes of the answer, the other servers are still asked.
    except Exception as error:
        print(f"{address}: {type(error).__name__}: {error}", file=sys.stderr)
        return None


def addresses_of(servers):
    """The addresses of servers.json, each once. What is none is said and left out."""
    if not isinstance(servers, list):
        raise SystemExit("servers.json is a list of host:port")
    good = []
    for address in servers:
        if split(address):
            good.append(address)
        else:
            print(f"servers.json: not host:port: {address!r}", file=sys.stderr)
    return list(dict.fromkeys(good))


def check(addresses, previous, now, allowed=is_public):
    """The results of one round. `previous` is what the last one published, or None."""
    before = {}
    try:
        for it in previous["servers"]:
            before[it["address"]] = it
    except (TypeError, KeyError):
        pass
    with concurrent.futures.ThreadPoolExecutor(32) as threads:
        answers = threads.map(lambda it: ask(it, allowed), addresses)
        servers = []
        for address, info in zip(addresses, answers):
            if info:
                servers.append({"address": address, "online": True, "last_seen": now, "info": info})
            else:
                last = before.get(address, {})
                seen = last.get("last_seen")
                servers.append({
                    "address": address,
                    "online": False,
                    "last_seen": seen if is_line(seen, 1, 32) else None,
                    "info": checked(last.get("info")),
                })
    # The fullest first, then those that do not answer.
    servers.sort(key=lambda it: (not it["online"], -(it["info"] or {}).get("players_online", 0), it["address"]))
    return {"checked": now, "servers": servers}


def when(stamp):
    """A time of the results, for a reader."""
    shown = stamp.replace("T", " ").removesuffix(":00Z").removesuffix("Z")
    return f'<time datetime="{html.escape(stamp)}">{html.escape(shown)} UTC</time>'


ACCOUNTS = {"required": "Needed", "optional": "Not needed", "off": "Not used"}


def card(number, server):
    escape = html.escape
    address, info = escape(server["address"]), server["info"]
    name = f"<bdi>{escape(info['name'])}</bdi>" if info else f"<bdi>{address}</bdi>"
    if server["online"]:
        state = '<p class="state online"><span aria-hidden="true">&#9679;</span> Online</p>'
    else:
        seen = f"last seen {when(server['last_seen'])}" if server["last_seen"] else "never seen"
        state = f'<p class="state offline"><span aria-hidden="true">&#9675;</span> Offline, {seen}</p>'
    parts = [f'<li><article aria-labelledby="server-{number}">', f'<h2 id="server-{number}">{name}</h2>', state]
    if info:
        if info["description"]:
            parts.append(f"<p><bdi>{escape(info['description'])}</bdi></p>")
        facts = [("Region", f"<bdi>{escape(info['region'])}</bdi>")]
        if server["online"]:
            facts.append(("Players", f"{info['players_online']} of {info['max_players']}"))
        else:
            facts.append(("Places", str(info["max_players"])))
        facts.append(("Account", ACCOUNTS[info["accounts"]]))
        facts.append(("Version", f"<bdi>{escape(info['version'])}</bdi>"))
        if info["tags"]:
            facts.append(("Tags", ", ".join(f"<bdi>{escape(it)}</bdi>" for it in info["tags"])))
        parts.append("<dl>" + "".join(f"<div><dt>{a}</dt><dd>{b}</dd></div>" for a, b in facts) + "</dl>")
    parts.append(
        f'<p class="address"><code>{address}</code> <button type="button" hidden data-address="{address}" '
        f'aria-describedby="server-{number}">Copy address</button></p></article></li>'
    )
    return "\n".join(parts)


def page(results, repository):
    """The page. `repository` is the address of the repository, where servers are added."""
    servers = results["servers"]
    if servers:
        listed = "<ul>\n" + "\n".join(card(n, it) for n, it in enumerate(servers, 1)) + "\n</ul>"
    else:
        listed = "<p>No server is on the list yet.</p>"
    add = html.escape(f"{repository}/blob/dev/server-list/README.md")
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self'; script-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'">
<meta name="referrer" content="no-referrer">
<title>SixM servers</title>
<link rel="stylesheet" href="style.css">
<script src="copy.js" defer></script>
</head>
<body>
<main>
<h1>SixM servers</h1>
<p>Copy an address and type it into the SixM launcher. Anybody runs a server, and its operator writes what
it says of itself here.</p>
<p class="quiet">Checked {when(results["checked"])}. The list is checked every 30 minutes, and can be late.
<a href="{add}">Add your server</a>.
<a href="../">Documentation</a>.</p>
<p id="said" role="status"></p>
{listed}
</main>
</body>
</html>
"""


def write(results, out, repository):
    out.mkdir(parents=True, exist_ok=True)
    (out / "index.html").write_text(page(results, repository), encoding="utf-8")
    (out / "results.json").write_text(json.dumps(results, indent=1) + "\n", encoding="utf-8")
    for name in ("style.css", "copy.js"):
        shutil.copy(HERE / name, out / name)
    for name in ("Overpass-Regular.ttf", "Overpass-Bold.ttf", "OFL.txt"):
        shutil.copy(FONTS / name, out / name)


def main():
    arguments = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    arguments.add_argument("--out", type=pathlib.Path, required=True, help="the folder for the page")
    arguments.add_argument("--previous", type=pathlib.Path, help="results.json as published last")
    arguments = arguments.parse_args()
    addresses = addresses_of(json.loads((HERE / "servers.json").read_text(encoding="utf-8")))
    previous = None
    if arguments.previous:
        try:
            previous = json.loads(arguments.previous.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            print(f"the last results cannot be read: {error}", file=sys.stderr)
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:00Z")
    repository = "{}/{}".format(
        os.environ.get("GITHUB_SERVER_URL", "https://github.com"),
        os.environ.get("GITHUB_REPOSITORY", "CodexisPhantom/sixm"),
    )
    write(check(addresses, previous, now), arguments.out, repository)


if __name__ == "__main__":
    main()
