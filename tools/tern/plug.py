#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Read, or power-cycle, a smart plug that powers the Tern box, through Home Assistant.

Not in use: the box is no longer on a smart plug (2026-12-28), so `cycle` refuses: it would
switch whatever is on that plug now. If a plug powers the box again, set
TERN_PLUG_POWERS_THE_BOX=yes.

    TERN_PLUG=switch.<id> tools/tern/plug.py state
    TERN_PLUG=switch.<id> tools/tern/plug.py cycle

HA_TOKEN (and optionally HA_URL) come from ~/.config/home-assistant.env, never from the command
line. The only writes it can make are switch.turn_off and switch.turn_on of TERN_PLUG.
"""
import json
import os
import re
import signal
import sys
import time
import urllib.error
import urllib.request

OFF_SECONDS = 10


def config():
    values = {}
    with open(os.path.expanduser("~/.config/home-assistant.env"), encoding="utf-8") as f:
        for line in f:
            key, sep, value = line.strip().removeprefix("export ").partition("=")
            if sep:
                values[key] = value.strip().strip("'\"")
    url = os.environ.get("HA_URL") or values.get("HA_URL")
    plug = os.environ.get("TERN_PLUG", "")
    if not url or not values.get("HA_TOKEN") or not re.fullmatch(r"switch\.[a-z0-9_]+", plug):
        sys.exit("need HA_URL, HA_TOKEN (~/.config/home-assistant.env) and TERN_PLUG=switch.<id>")
    return url.rstrip("/"), values["HA_TOKEN"], plug


URL, TOKEN, PLUG = config()


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Refuses every redirect, so the token is never sent anywhere else."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(req.full_url, code, "redirect refused", headers, fp)


OPENER = urllib.request.build_opener(NoRedirect)


def interrupted(signum, frame):
    raise KeyboardInterrupt


def call(path, body=None):
    request = urllib.request.Request(
        URL + path,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"},
    )
    with OPENER.open(request, timeout=10) as response:
        return json.load(response)


def state():
    return call("/api/states/" + PLUG)


def switch(on):
    """Turns the plug on or off and waits until Home Assistant reports it."""
    wanted = "on" if on else "off"
    call("/api/services/switch/turn_" + wanted, {"entity_id": PLUG})
    for _ in range(20):
        if state()["state"] == wanted:
            return
        time.sleep(0.5)
    raise RuntimeError("the plug did not report " + wanted)


def restore():
    """Turns the plug back on, however long Home Assistant takes to answer."""
    for attempt in range(60):
        try:
            switch(True)
            return
        except Exception as error:  # any failure: the box must not stay off
            print(f"turning on failed (try {attempt + 1}): {error}", file=sys.stderr)
            time.sleep(5)
    sys.exit("THE PLUG IS STILL OFF: turn it on in Home Assistant")


def show():
    s = state()
    print("plug:", s["attributes"].get("friendly_name"), "->", s["state"])


def main():
    command = sys.argv[1] if len(sys.argv) == 2 else ""
    if command == "state":
        show()
    elif command == "cycle":
        if os.environ.get("TERN_PLUG_POWERS_THE_BOX") != "yes":
            sys.exit("refused: the box is no longer on a smart plug (see the top of this file)")
        current = state()["state"]
        if current == "off":
            sys.exit("the plug is already off; not switching anything")
        if current != "on":
            sys.exit("the plug is unavailable; not switching")
        signal.signal(signal.SIGTERM, interrupted)
        signal.signal(signal.SIGINT, interrupted)
        try:
            switch(False)
            print("off")
            time.sleep(OFF_SECONDS)
        finally:
            restore()
        show()
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
