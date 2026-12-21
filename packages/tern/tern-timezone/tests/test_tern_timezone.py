#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-timezone, in a temporary directory and with the network stubbed (a
server on the loopback address stands in for a service): no test asks anything of anyone.
Self-contained: not installed into the image.

    python3 -I -B packages/tern/tern-timezone/tests/test_tern_timezone.py

Prints "all N checks passed".
"""
import http.server
import importlib.machinery
import importlib.util
import os
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

here = os.path.dirname(os.path.abspath(__file__))
path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    here, "..", "scripts", "tern-timezone")
loader = importlib.machinery.SourceFileLoader("ttz", path)
spec = importlib.util.spec_from_loader("ttz", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
m.log = lambda text: None
m.WIREGUARD_CONFIG = m.WIREGUARD_LINK = "/nonexistent"
ok = 0


def check(cond, what):
    global ok
    if not cond:
        raise SystemExit("FAIL: " + str(what))
    ok += 1


with tempfile.TemporaryDirectory() as d:
    zi = os.path.join(d, "zoneinfo")
    for name in ("Europe/Paris", "America/Argentina/Ushuaia", "Etc/GMT+5", "UTC"):
        p = os.path.join(zi, name)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(b"TZif2" + bytes(40))
    with open(os.path.join(zi, "Europe", "notes"), "w") as f:
        f.write("not a zone")
    with open(os.path.join(d, "secret"), "wb") as f:
        f.write(b"TZif2")
    os.symlink(os.path.join(d, "secret"), os.path.join(zi, "Europe", "Out"))

    # a name is a zone only as a TZif file inside the system's zones
    for good in ("Europe/Paris", "America/Argentina/Ushuaia", "Etc/GMT+5", "UTC"):
        check(m.is_zone(good, zi), good)
    for bad in ("", "Europe/Nowhere", "Europe/notes", "../secret", "Europe/../../secret",
                "/etc/passwd", "Europe/", "Europe//Paris", "Europe/Out",
                "Europe/Par is", "E" * 80):
        check(not m.is_zone(bad, zi), bad)

    # an answer's text: JSON, escaped JSON, plain text, a page of nonsense
    check(m.zone_in(b'{"timezone": {"id": "Europe/Paris"}}', zi) == "Europe/Paris",
          "json")
    check(m.zone_in(b'{"tz":"America\\/Argentina\\/Ushuaia"}', zi)
          == "America/Argentina/Ushuaia", "escaped")
    check(m.zone_in(b"Etc/GMT+5\n", zi) == "Etc/GMT+5", "text")
    check(m.zone_in(b"<html>a/b text/html Europe/Nowhere</html>", zi) is None, "nonsense")
    check(m.zone_in(b"\xff\xfe", zi) is None, "bytes")

    # the services in order: a failure or an answer without a zone goes to the next
    asked = []

    def get(url):
        asked.append(url)
        if "first" in url:
            raise OSError("down")
        if "second" in url:
            return b"rate limited"
        return b"Europe/Paris"

    check(m.lookup(("https://first/x", "https://second/x", "https://third/x"), get, zi)
          == "Europe/Paris", "third")
    check(len(asked) == 3, asked)
    check(m.lookup(("https://first/x",), get, zi) is None, "none")

    # applying: the stored line and the link, each replaced whole; nothing when unchanged
    link = os.path.join(d, "run", "localtime")
    store = os.path.join(d, "cache", "timezone")
    os.makedirs(os.path.dirname(link))
    os.symlink(os.path.join(zi, "UTC"), link)
    check(m.current(link, zi) == "UTC", "starts UTC")
    check(m.apply("Europe/Paris", link, store, zi), "changed")
    check(open(store).read() == "TIMEZONE=Europe/Paris\n", "stored")
    check(os.readlink(link) == os.path.join(zi, "Europe/Paris"), "linked")
    check(not m.apply("Europe/Paris", link, store, zi), "unchanged")
    check(sorted(os.listdir(os.path.dirname(link))) == ["localtime"], "no leftovers")
    check(sorted(os.listdir(os.path.dirname(store))) == ["timezone"], "no leftovers")

    # a round: a zone by hand wins and nothing is asked; without one, the lookup's
    paths = {"manual": os.path.join(d, "manual"), "link": link, "store": store,
             "zoneinfo": zi}
    m.SERVICES = ("https://third/x",)
    asked.clear()
    with open(paths["manual"], "w") as f:
        f.write("# mine\nEtc/GMT+5\n")
    check(m.settle(get, paths) == ("Etc/GMT+5", True), "by hand")
    check(asked == [] and m.current(link, zi) == "Etc/GMT+5", "nothing asked")
    with open(paths["manual"], "w") as f:
        f.write("Europe/Nowhere\n")
    check(m.settle(get, paths) == ("Europe/Paris", False),
          "a bad name by hand: looked up")
    os.unlink(paths["manual"])
    m.SERVICES = ("https://first/x",)
    check(m.settle(get, paths) == (None, False), "no answer: nothing set")
    check(m.current(link, zi) == "Europe/Paris", "the zone stays")

    # WireGuard on: nothing asked, the zone in place stays; a zone by hand still counts
    m.SERVICES = ("https://third/x",)
    m.apply("Etc/GMT+5", link, store, zi)
    asked.clear()
    check(m.settle(get, paths, lambda: True) == ("Etc/GMT+5", False), "tunnelled")
    check(asked == [] and m.current(link, zi) == "Etc/GMT+5", "nothing asked")
    with open(paths["manual"], "w") as f:
        f.write("UTC\n")
    check(m.settle(get, paths, lambda: True) == ("UTC", True), "by hand through a tunnel")
    os.unlink(paths["manual"])
    answers = [False, True]
    check(m.settle(get, paths, lambda: answers.pop(0)) == ("UTC", False),
          "switched on during the lookup: the answer dropped")
    check(len(asked) == 1 and m.current(link, zi) == "UTC", "not applied")
    check(m.settle(get, paths, lambda: False) == ("Europe/Paris", False), "off: again")

    # on or off, as tern-wireguard's status says; on when it can't say
    config = os.path.join(d, "wg.conf")
    interface = os.path.join(d, "tern-wg0")
    tool = os.path.join(d, "tern-wireguard")

    def says(text, code=0):
        with open(tool, "w") as f:
            f.write("#!/bin/sh\nprintf '%s\\n'\nexit %d\n" % (text, code))
        os.chmod(tool, 0o755)
        return m.tunnelled(tool, config, interface)

    check(not says("enabled=yes"), "no config")
    open(config, "w").close()
    check(says("config=ok\\nenabled=yes\\nstate=connecting"), "on, before the tunnel")
    check(not says("config=ok\\nenabled=no\\nstate=off"), "off")
    check(says("enabled=no", 1), "a failing status")
    check(m.tunnelled(os.path.join(d, "none"), config, interface), "no tool")
    open(interface, "w").close()
    check(says("enabled=no"), "the tunnel not yet down")

# fetching: only https, no redirect followed (to http or anywhere), the answer capped in
# size and in time. A server on the loopback address plays the service over plain HTTP:
# the opener's refusal of redirects doesn't depend on the scheme.
check(m.USER_AGENT == "tern-timezone/1", "a generic User-Agent")
for url in ("http://ipinfo.io/timezone", "ftp://x/y", "file:///etc/passwd"):
    try:
        m.fetch(url)
        check(False, url)
    except ValueError:
        check(True, url)

served = []


class Service(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        served.append(self.path)
        if self.path.startswith("/to-"):
            scheme = self.path[len("/to-"):]
            self.send_response(302)
            self.send_header("Location", "%s://127.0.0.1:%d/landed" % (scheme, port))
            self.end_headers()
        else:
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"Europe/Paris " * 1000)

    def log_message(self, *args):
        pass


server = http.server.HTTPServer(("127.0.0.1", 0), Service)
port = server.server_address[1]
thread = threading.Thread(target=server.serve_forever, daemon=True)
thread.start()
try:
    for scheme in ("http", "https"):
        served.clear()
        try:
            m.OPENER.open("http://127.0.0.1:%d/to-%s" % (port, scheme), timeout=5)
            check(False, "redirect to " + scheme + " followed")
        except urllib.error.HTTPError as e:
            check(e.code == 302, "redirect to %s refused" % scheme)
        check(served == ["/to-" + scheme], "nothing asked after the redirect")
    with m.OPENER.open("http://127.0.0.1:%d/big" % port, timeout=5) as r:
        body = m.read_capped(r, time.monotonic() + 5)
    check(len(body) == m.MAX_BODY, "the answer cut at MAX_BODY")
    check(body.startswith(b"Europe/Paris Europe/Paris"), "the answer's start kept")
    with m.OPENER.open("http://127.0.0.1:%d/slow" % port, timeout=5) as r:
        try:
            m.read_capped(r, time.monotonic() - 1)
            check(False, "past the deadline")
        except TimeoutError:
            check(True, "past the deadline: refused")
finally:
    server.shutdown()
    server.server_close()

# the opener verifies certificates and refuses redirects (no stock redirect handler left)
handlers = [type(h) for h in m.OPENER.handlers]
check(m.NoRedirect in handlers, "NoRedirect installed")
check(urllib.request.HTTPRedirectHandler not in handlers, "no stock redirect handler")
https = [h for h in m.OPENER.handlers if isinstance(h, urllib.request.HTTPSHandler)]
check(len(https) == 1 and https[0]._context.verify_mode == 2
      and https[0]._context.check_hostname, "certificates and host names checked")

print("all %d checks passed" % ok)
