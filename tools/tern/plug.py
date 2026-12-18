#!/usr/bin/env python3
"""Read, or power-cycle, the smart plug that powers the Tern box, through Home Assistant.

    TERN_PLUG=switch.<id> tools/tern/plug.py state
    TERN_PLUG=switch.<id> tools/tern/plug.py cycle

HA_TOKEN (and optionally HA_URL) come from ~/.config/home-assistant.env, never from the command
line. The only writes it can make are switch.turn_off and switch.turn_on of TERN_PLUG.
"""
import json
import os
import sys
import time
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
    if not url or not values.get("HA_TOKEN") or not plug.startswith("switch."):
        sys.exit("need HA_URL, HA_TOKEN (~/.config/home-assistant.env) and TERN_PLUG=switch.<id>")
    return url.rstrip("/"), values["HA_TOKEN"], plug


URL, TOKEN, PLUG = config()


def call(path, body=None):
    request = urllib.request.Request(
        URL + path,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=10) as response:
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
        if state()["state"] not in ("on", "off"):
            sys.exit("the plug is unavailable; not switching")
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
