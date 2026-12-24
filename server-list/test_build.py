"""Tests of build.py against a small server that behaves badly: python3 -m unittest discover server-list"""

import json
import pathlib
import socket
import socketserver
import tempfile
import threading
import time
import unittest
from unittest import mock

import build

GOOD = {
    "name": "Vice Beach",
    "description": "Serious roleplay.",
    "region": "eu-west",
    "tags": ["rp"],
    "players_online": 31,
    "max_players": 64,
    "accounts": "optional",
    "version": "0.1.0",
    "protocol": 1,
    "game_build": None,
    "server_key": "AAAA",
}
NOW = "2026-12-24T14:07:00Z"


def ok(body, length=True):
    head = f"content-length: {len(body)}\r\n" if length else ""
    return f"HTTP/1.1 200 OK\r\n{head}\r\n".encode() + body


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, behave):
        self.behave, self.requests = behave, []
        super().__init__(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.serve_forever, args=(0.01,), daemon=True).start()
        self.address = f"127.0.0.1:{self.server_address[1]}"


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        self.server.requests.append(self.request.recv(4096))
        try:
            self.server.behave(self.request)
        except OSError:
            pass


def answers(answer):
    return lambda connection: connection.sendall(answer)


def anybody(_):
    return True


class Test(unittest.TestCase):
    def server(self, behave):
        server = Server(behave)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return server

    def info(self, **change):
        return self.server(answers(ok(json.dumps(GOOD | change).encode()))).address

    def test_a_good_server_is_read(self):
        server = self.server(answers(ok(json.dumps(GOOD).encode(), length=False)))
        for address in (self.info(), server.address):
            self.assertEqual(build.ask(address, anybody)["players_online"], 31)
        self.assertTrue(server.requests[0].startswith(b"GET /info.json HTTP/1.0\r\n"))

    def test_bad_answers_are_refused_and_the_others_are_still_read(self):
        target = self.server(answers(ok(json.dumps(GOOD).encode())))

        def slow(connection):
            for byte in ok(json.dumps(GOOD).encode()):
                time.sleep(0.1)
                connection.sendall(bytes([byte]))

        def endless(connection):
            connection.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            while True:
                connection.sendall(b" " * 4096)

        bad = [
            slow,
            endless,
            lambda connection: time.sleep(3),
            answers(f"HTTP/1.1 302 Found\r\nlocation: http://{target.address}/info.json\r\n\r\n".encode()),
            answers(ok(b" " * (build.MAX_BODY + 1))),
            answers(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{"),
            answers(b"HTTP/1.1 500 No\r\n\r\n{}"),
            answers(b"SSH-2.0-OpenSSH\r\n"),
            answers(ok(b"not json")),
            answers(ok(b"[" * 10_000)),
            answers(ok(b'{"name": "half"}')),
        ]
        bad += [
            answers(ok(json.dumps(GOOD | change).encode()))
            for change in (
                {"name": "n" * 65},
                {"name": "two\nlines"},
                {"name": "half \ud800"},
                {"tags": ["t"] * 9},
                {"players_online": True},
                {"players_online": 10**30},
                {"max_players": 0},
                {"accounts": "maybe"},
            )
        ]
        addresses = [self.server(it).address for it in bad] + [self.info()]
        with mock.patch.object(build, "TIME_LIMIT", 1.0):
            started = time.monotonic()
            results = build.check(addresses, None, NOW, anybody)
            self.assertLess(time.monotonic() - started, 2.5)
        online = [it["address"] for it in results["servers"] if it["online"]]
        self.assertEqual(online, [addresses[-1]])
        self.assertEqual(target.requests, [], "a redirect is not followed")

    def test_private_and_local_addresses_are_not_asked(self):
        for address in (
            "127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "100.64.0.1", "169.254.169.254",
            "0.0.0.0", "224.0.0.1", "255.255.255.255", "168.63.129.16", "::1", "::", "fe80::1", "fc00::1",
            "::ffff:127.0.0.1", "::ffff:8.8.8.8", "64:ff9b::7f00:1", "2002:7f00:1::", "2001:db8::1", "ff02::1",
        ):
            self.assertFalse(build.is_public(address), address)
        for address in ("8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"):
            self.assertTrue(build.is_public(address), address)
        server = self.server(answers(ok(json.dumps(GOOD).encode())))
        port = server.server_address[1]
        for address in (server.address, f"localhost:{port}", f"[::1]:{port}", f"2130706433:{port}"):
            self.assertIsNone(build.ask(address), address)
        self.assertEqual(server.requests, [])

    def test_the_connection_goes_to_the_address_that_was_checked(self):
        server = self.server(answers(ok(json.dumps(GOOD).encode())))
        port = server.server_address[1]

        def names(*addresses):
            found = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", (it, port)) for it in addresses]
            return mock.patch.object(socket, "getaddrinfo", return_value=found)

        # A name with one address that is fine and one that is not.
        with names("8.8.8.8", "127.0.0.1"):
            self.assertIsNone(build.ask(f"both.example:{port}"))
        with names("127.0.0.1") as lookup:
            self.assertIsNotNone(build.ask(f"name.example:{port}", anybody))
            self.assertEqual(lookup.call_count, 1, "one lookup, and the connection takes its answer")
        self.assertEqual(len(server.requests), 1)

    def test_a_name_that_takes_too_long_is_given_up(self):
        with mock.patch.object(socket, "getaddrinfo", lambda *a, **k: time.sleep(3)):
            with mock.patch.object(build, "TIME_LIMIT", 0.2):
                started = time.monotonic()
                self.assertIsNone(build.ask("slow.example:1"))
                self.assertLess(time.monotonic() - started, 1.0)

    def test_a_server_that_stopped_is_offline_with_the_time_it_was_last_seen(self):
        address = self.info()
        first = build.check([address], None, NOW, anybody)
        with mock.patch.object(build, "ask", return_value=None):
            later = build.check([address, "new.example:1"], first, "2026-12-24T14:37:00Z")
        stopped, never = sorted(later["servers"], key=lambda it: it["last_seen"] is None)
        self.assertEqual((stopped["online"], stopped["last_seen"]), (False, NOW))
        self.assertEqual(stopped["info"]["name"], "Vice Beach")
        self.assertEqual((never["last_seen"], never["info"]), (None, None))
        text = build.page(later, "https://example.org/r")
        self.assertIn("Offline, last seen", text)
        self.assertIn("never seen", text)
        for broken in ([], {"servers": [1]}, {"servers": [{"address": address, "info": 1}]}):
            build.check([], broken, NOW)

    def test_what_a_server_says_is_escaped(self):
        nasty = '<script>alert(1)</script> "&'
        address = self.info(name=nasty, description=nasty, region="<b>", tags=["<img src=x>"], version='">')
        results = build.check([address], None, NOW, anybody)
        text = build.page(results, "https://example.org/r")
        self.assertIn("&lt;script&gt;alert(1)&lt;/script&gt; &quot;&amp;", text)
        for raw in ("<script>alert", "<b>", "<img", '">"'):
            self.assertNotIn(raw, text)

    def test_the_list_of_the_repository_is_good(self):
        listed = json.loads((pathlib.Path(build.HERE) / "servers.json").read_text(encoding="utf-8"))
        self.assertEqual(build.addresses_of(listed), listed, "host:port, and each once")

    def test_the_folder_of_an_empty_list_says_so_and_loads_nothing_from_elsewhere(self):
        with tempfile.TemporaryDirectory() as folder:
            out = pathlib.Path(folder)
            build.write(build.check([], None, NOW), out, "https://example.org/r")
            text = (out / "index.html").read_text(encoding="utf-8")
            self.assertIn("No server is on the list yet.", text)
            self.assertIn("default-src 'none'", text)
            self.assertNotIn('src="http', text)
            for name in ("style.css", "copy.js", "results.json", "Overpass-Regular.ttf", "OFL.txt"):
                self.assertTrue((out / name).stat().st_size, name)


if __name__ == "__main__":
    unittest.main()
