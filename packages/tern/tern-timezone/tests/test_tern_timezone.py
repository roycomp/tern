#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-timezone, in a temporary directory and with the network stubbed: no test
asks anything of anyone. Self-contained: not installed into the image.

    python3 -I -B packages/tern/tern-timezone/tests/test_tern_timezone.py

Prints "all N checks passed".
"""
import importlib.machinery
import importlib.util
import os
import sys
import tempfile

here = os.path.dirname(os.path.abspath(__file__))
path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "scripts", "tern-timezone")
loader = importlib.machinery.SourceFileLoader("ttz", path)
spec = importlib.util.spec_from_loader("ttz", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
m.log = lambda text: None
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
                "/etc/passwd", "Europe/", "Europe//Paris", "Europe/Out", "Europe/Par is",
                "E" * 80):
        check(not m.is_zone(bad, zi), bad)

    # an answer's text: JSON, escaped JSON, plain text, a page of nonsense
    check(m.zone_in(b'{"timezone": {"id": "Europe/Paris"}}', zi) == "Europe/Paris", "json")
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
    paths = {"manual": os.path.join(d, "manual"), "link": link, "store": store, "zoneinfo": zi}
    m.SERVICES = ("https://third/x",)
    asked.clear()
    with open(paths["manual"], "w") as f:
        f.write("# mine\nEtc/GMT+5\n")
    check(m.settle(get, paths) == ("Etc/GMT+5", True), "by hand")
    check(asked == [] and m.current(link, zi) == "Etc/GMT+5", "nothing asked")
    with open(paths["manual"], "w") as f:
        f.write("Europe/Nowhere\n")
    check(m.settle(get, paths) == ("Europe/Paris", False), "a bad name by hand: looked up")
    os.unlink(paths["manual"])
    m.SERVICES = ("https://first/x",)
    check(m.settle(get, paths) == (None, False), "no answer: nothing set")
    check(m.current(link, zi) == "Europe/Paris", "the zone stays")

print("all %d checks passed" % ok)
