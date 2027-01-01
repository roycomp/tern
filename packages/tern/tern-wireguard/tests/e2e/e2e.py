#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""tern-wireguard, the real program, between network namespaces (harness.py). The checks
are in independent groups; run.sh runs each in a container of its own, side by side.

    e2e.py GROUP | --list
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from harness import (CACHE, CONFIG, ENDPOINT, IP, LOG, NAMED, RUN, WEB, WEB6,  # noqa: E402
                     Box, all_ways, check, clear, connected, leaks, lookup, lookups,
                     network_up, probe, processes_over, reaches, read, restored, run_tool,
                     section, sh, sniffed, snapshot, status, tool, wait, wireguard_seen)

KEPT = CACHE + "/handshake"


def off_notes():
    try:
        return [n for n in os.listdir(CACHE) if n.startswith("off-")]
    except OSError:
        return []


def link_index():
    return sh("%s -o link show tern-wg0" % IP, "box", fail=False).split(":")[0]


def rules(version="-4"):
    return sh("%s %s rule" % (IP, version), "box")


def service_off():
    wait("off", 10, lambda: status()["state"] == "off"
         and not os.path.exists(RUN + "/active"))


def all_through(what):
    """The internet by the tunnel only, a bound socket nowhere, nothing on the wire."""
    clear()
    ways = all_ways()
    for name, seen in ways.items():
        if name.endswith("eth0"):
            check(seen is None, "bound to eth0 %s: %s %s" % (what, name, seen))
        else:
            want = "10.200.0.2" if name.startswith("v4") else "fd00:200::2"
            check(seen == want, "through the tunnel %s: %s %s" % (what, name, seen))
    check(not leaks(), "nothing outside the tunnel %s: %s" % (what, leaks()[:5]))


def direct(what):
    ways = all_ways()
    check(all(v in ("10.7.0.2", "fd00:7::2") for v in ways.values()),
          "direct %s: %s" % (what, ways))


# --- the groups ----------------------------------------------------------------------

def tunnel():
    box = Box()
    section("before: no VPN, everything goes straight out")
    check(status() == {"config": "none", "enabled": "no", "state": "off"}, "status none")
    direct("before")
    check(leaks(), "the watcher sees direct traffic")
    box.lan_works("without a config")

    section("import: connects by itself, everything through the tunnel")
    tool("import", "-", data=box.config())
    connected()
    s = status()
    check(s["enabled"] == "yes" and s["endpoint"] == "vpn.example.test:51820"
          and s["ignored"] == "PostUp" and "handshake" in s and "problem" not in s, str(s))
    check(not os.path.exists("/run/e2e/postup"), "PostUp never run")
    check(os.stat(CONFIG).st_mode & 0o777 == 0o600, "0600")
    all_through("after import")
    check(wireguard_seen() > 0, "WireGuard's packets")
    check("nameserver 10.200.0.1" in read("/etc/resolv.conf"), "the config's DNS")
    check(lookup() == WEB, "names asked through the tunnel: %s" % lookup())
    clear()
    check(probe("udp", "10.7.0.1", port=53)[0] == "fail", "no DNS to the router")
    check(probe("udp", "10.7.0.1", port=53, dev="eth0")[0] == "fail",
          "nor from a socket bound to eth0 (ConnMan's)")
    check(not leaks(), "no query on the wire: %s" % leaks()[:5])
    box.lan_works("with the tunnel up")
    clear()
    sh("python3 -I -c \"import socket;s=socket.socket(2,2);"
       "s.setsockopt(socket.SOL_SOCKET,25,b'eth0');s.sendto(b'x',('224.0.0.251',5353));"
       "t=socket.socket(2,2);t.sendto(b'x',('239.255.255.250',1900))\"", "box")
    time.sleep(0.5)
    check({p["dst"] for p in sniffed() if p.get("proto") == 17} >= {
        "224.0.0.251", "239.255.255.250"}, "multicast (mDNS, SSDP) stays on the LAN")
    check(sh("wg show tern-wg0 fwmark", "box").strip() == "0xca6c", "fwmark")
    check(sh("cat /proc/sys/net/ipv4/conf/all/src_valid_mark", "box").strip() == "1",
          "sysctl")

    section("nothing new comes in from the tunnel")
    check(probe("tcp", "10.200.0.2", port=22, ns="inet")[0] == "fail", "SSH from the tunnel")
    check(sh("busybox ping -c 1 -W 2 10.200.0.2 >/dev/null && echo yes", "inet",
             fail=False).strip() == "yes", "a ping is answered")

    section("NTP through the tunnel (a big step: two servers), and the handshake kept")
    for server in ("198.51.100.123", "198.51.100.124"):
        wait("asked NTP " + server, 15,
             lambda: "ntp 10.200.0.2 " + server in read("/run/e2e/inet.log"))
    wait("handshake kept", 5, lambda: os.path.exists(KEPT))
    wait("tried to set the clock (refused in a container)", 10,
         lambda: "could not set the clock" in read(LOG))

    section("rules and routes hold still (no loop of our own changes)")
    monitor = sh("timeout 6 %s monitor link address route rule || true" % IP, "box")
    check(monitor.strip() == "", "changes while idle: " + monitor[:600])
    both = sh("ip rule; ip -6 rule", "box")
    check(both.count("fwmark 0xca6c") == 2 and both.count("suppress_prefixlength") == 2,
          "one rule each: " + both)

    section("ConnMan's doings: its resolv.conf, host routes, a route by the router")
    os.symlink("/run/connman/resolv.conf", "/run/libreelec/r.new")
    os.replace("/run/libreelec/r.new", "/run/libreelec/resolv.conf")
    wait("the override is back", 6,
         lambda: "nameserver 10.200.0.1" in read("/etc/resolv.conf"))
    sh("%s route add %s/32 via 10.7.0.1" % (IP, WEB), "box")
    wait("a host route by the router is taken into the tunnel", 8,
         lambda: reaches(WEB) == "10.200.0.2")
    sh("%s route del %s/32" % (IP, WEB), "box")
    wait("its rule goes with it", 8, lambda: "to %s " % WEB not in rules())
    box.finish()


def closed():
    box = Box()
    box.start()

    section("the server goes away: closed, and nothing on the wire but WireGuard")
    box.server_down()
    box.closed("with the server gone")
    clear()
    check(probe("udp", "10.7.0.1", port=53)[0] == "fail", "no DNS to the router")
    check(probe("udp", "8.8.8.8", port=53, dev="eth0")[0] == "fail", "no DNS out")
    time.sleep(3)
    check(not leaks(), "leaks: %s" % leaks()[:8])

    section("kill -9 the service: closed, and it comes back")
    box.supervisor.enabled = False
    box.supervisor.process.kill()
    time.sleep(1)
    box.closed("after a crash")
    box.server_up()
    box.supervisor.enabled = True
    connected(40)

    section("control: without the nftables chain a bound socket would get out")
    box.stop_for_good()
    sh("nft delete table inet tern_wireguard", "box")
    clear()
    probe("tcp", WEB, dev="eth0")
    check(leaks(), "routing alone is no guarantee (the chain is what holds it)")
    box.go_on()
    connected(40)
    check(reaches(WEB, dev="eth0") is None, "closed again")

    section("the table emptied or altered by hand: loaded again, and only then")

    def table(flags="-s"):
        return sh("nft %s list table inet tern_wireguard" % flags, "box", fail=False)

    whole = table()
    for how in ("flush table inet tern_wireguard",
                "flush chain inet tern_wireguard output",
                "insert rule inet tern_wireguard output accept",
                "delete table inet tern_wireguard"):
        sh("nft " + how, "box")
        check(table() != whole, "altered by " + how)
        box.lan_works("right after nft " + how)
        check(reaches(WEB) in (None, "10.200.0.2"), "the routes still hold after " + how)
        wait("loaded again after " + how, 15, lambda: table() == whole)
        check(reaches(WEB, dev="eth0") is None, "a bound socket closed again: " + how)
        box.lan_works("once loaded again after " + how)
    check("the nftables table was changed" in read(LOG), "said")
    # with its handles, which another load would change
    held = table("-a -s")
    time.sleep(25)
    check(table("-a -s") == held, "left alone while nothing changes")

    section("the cable out and in")
    sh("%s link set eth0 down" % IP, "box")
    wait("no network seen", 45,
         lambda: status().get("problem") == "no-network" or status()["state"] == "connected")
    clear()
    network_up()
    wait("through again", 40, lambda: reaches(WEB) == "10.200.0.2")
    check(not leaks(), "leaks: %s" % leaks()[:8])
    box.finish()


TO_THE_LAN = """
import socket, time
s = socket.socket()
s.settimeout(3)
t = time.monotonic()
try:
    s.connect(("10.7.0.53", 80))
    print("connected from", s.getsockname()[0])
except OSError as e:
    print("refused" if time.monotonic() - t < 1 else "hung", "as", s.getsockname()[0], e)
"""


def gap():
    """No address on the local network for a while, as after a suspend."""
    box = Box()
    box.start()
    tool("import", "-", data=box.config())
    connected()
    Box.put("/run/e2e/to-the-lan.py", TO_THE_LAN)

    def to_the_lan():
        return sh("python3 -I /run/e2e/to-the-lan.py", "box").strip()

    section("with its address: straight to a local host")
    check(to_the_lan() == "connected from 10.7.0.2", to_the_lan())
    wait("its own subnets' rule", 15, lambda: "to 10.7.0.0/24 lookup main unreachable" in rules())
    check("to fd00:7::/64 lookup main unreachable" in rules("-6"), rules("-6"))

    section("without one: refused at once, never begun in the tunnel; direct again after")
    sh("%s addr flush dev eth0" % IP, "box")
    said = to_the_lan()
    check(said.startswith("refused"), said)
    time.sleep(12)                          # the service has looked at the network again
    check("to 10.7.0.0/24 lookup main unreachable" in rules(), "still there: %s" % rules())
    said = to_the_lan()
    check(said.startswith("refused"), said)
    network_up()
    said = to_the_lan()
    check(said == "connected from 10.7.0.2", "at once: " + said)
    wait("through again", 40, lambda: reaches(WEB) == "10.200.0.2")

    section("off: no rule stays")
    tool("off")
    service_off()
    check(" unreachable" not in rules() + rules("-6"), rules())
    box.finish()


def boot():
    box = Box()
    before = snapshot()
    box.start()

    section("off: everything as before")
    tool("off")
    service_off()
    restored(before, "after off")
    check(os.path.exists(CONFIG) and status()["enabled"] == "no", "config kept")
    check(reaches(WEB) == "10.7.0.2" and reaches(WEB, dev="eth0") == "10.7.0.2",
          "direct again")

    section("on again")
    tool("on")
    connected(40)

    section("a boot: the guard before the network, then the service")
    box.reboot()
    tool("guard")
    check(status()["state"] == "connecting", "status after the guard: %s" % status())
    clear()
    network_up()
    time.sleep(2)
    box.closed("at boot, before the service runs")
    box.go_on()
    connected(40)

    section("a stop keeps the newest handshake's time, not only each quarter hour's")

    def kept():
        with open(KEPT) as f:
            return max(json.load(f).values())

    def shaken():
        return int(sh("wg show tern-wg0 latest-handshakes", "box").split()[1])
    wait("handshake kept", 10, lambda: os.path.exists(KEPT))
    first = kept()
    time.sleep(1)                               # a later second than the first's
    box.server_down()
    box.server_up()
    # data with no answer to it: the box starts a new handshake
    wait("a new handshake", 60, lambda: reaches(WEB) is not None and shaken() > first)
    time.sleep(12)                              # the service looks every 10 s
    check(kept() == first, "not written again so soon")
    box.supervisor.stop_service()
    check(kept() == shaken(), "written at the stop: %d %d" % (kept(), shaken()))
    box.go_on()
    connected(40)

    section("a clock behind the last handshake")
    with open(KEPT) as f:
        kept = json.load(f)
    with open(KEPT, "w") as f:
        json.dump({k: int(time.time()) + 4000000 for k in kept}, f)
    box.new_log()
    box.supervisor.stop_service()
    box.supervisor.start_service()
    wait("moves the clock up", 15, lambda: "behind the last handshake" in read(LOG))
    connected(40)

    section("no IPv6 in the config: IPv6 is closed")
    tool("import", "-", data=box.config("0.0.0.0/0", "10.200.0.2/32"))
    connected(40)
    clear()
    ways = all_ways()
    check(ways["v4 tcp -"] == "10.200.0.2" and ways["v4 udp -"] == "10.200.0.2", str(ways))
    check(not any(v for k, v in ways.items() if k.startswith("v6") or k.endswith("eth0")),
          "v6 closed: %s" % ways)
    check(not leaks(), "leaks: %s" % leaks()[:8])
    box.finish()


def files():
    box = Box()
    before = snapshot()
    box.start()

    section("a config of 64 KiB, the core's limit, is taken; a byte more isn't")
    largest = box.config() + b"#" * (65536 - len(box.config()))
    check("refused: too-big" in tool("import", "-", data=largest + b"#", expect=3), "65537")
    tool("import", "-", data=largest)
    wait("the service takes it", 15, lambda: os.path.getsize(CONFIG) == 65536
         and status()["config"] == "ok")
    connected(40)

    section("a broken file copied over: the tunnel stays, the status says so")
    Box.put(CONFIG, "[Interface]\nPrivateKey = half\n")
    wait("says invalid", 10, lambda: status().get("config") == "invalid")
    time.sleep(5)
    s = status()
    check(s["reason"] == "bad-private-key" and s["state"] == "connected"
          and s["endpoint"] == "vpn.example.test:51820", str(s))
    check(reaches(WEB) == "10.200.0.2", "the running tunnel")
    box.supervisor.stop_service()
    box.supervisor.start_service()
    time.sleep(5)
    check(status()["state"] == "connected" and reaches(WEB) == "10.200.0.2",
          "and after a restart of the service: %s" % status())

    section("off, a copied file turns it on again")
    tool("import", "-", data=box.config())
    connected(40)
    tool("off")
    service_off()
    wait("the service ended", 10, lambda: not box.supervisor.running())
    Box.put(CONFIG, box.config().decode())
    time.sleep(3)
    check(status()["enabled"] == "no", "the file that was switched off stays off")
    direct("while off")
    with open("/tmp/new.conf", "wb") as f:
        f.write(box.config() + b"# new\n")
    os.chmod("/tmp/new.conf", 0o644)
    with open("/tmp/new.conf", "rb") as f:
        Box.put(CONFIG, f.read().decode())
    os.chmod(CONFIG, 0o644)
    connected(40)
    all_through("after the new file")
    check(os.stat(CONFIG).st_mode & 0o777 == 0o600, "mode put right")

    section("then a file that doesn't parse: still on, also at the next boot")
    Box.put(CONFIG, "[Interface]\nPrivateKey = half\n")
    wait("says invalid", 10, lambda: status().get("config") == "invalid")
    time.sleep(5)
    check(status()["enabled"] == "yes" and status()["state"] == "connected", str(status()))
    all_through("with a broken file over an off one")
    box.supervisor.stop_service()
    box.supervisor.start_service()
    time.sleep(5)
    check(status()["enabled"] == "yes", "after a restart: %s" % status())
    all_through("after a restart with the broken file")
    box.reboot()
    tool("guard")
    check(status()["enabled"] == "yes", "at boot: %s" % status())
    clear()
    network_up()
    time.sleep(2)
    box.closed("at a boot with the broken file")
    box.go_on()
    time.sleep(6)
    s = status()
    check(s["enabled"] == "yes" and s["state"] == "failed" and s["config"] == "invalid", str(s))
    box.closed("with the service on the broken file")
    check(not off_notes(), "off's note went once another file was on")

    section("remove: everything as before")
    tool("import", "-", data=box.config())
    connected(40)
    tool("remove")
    wait("removed", 10, lambda: not os.path.exists(RUN + "/active"))
    restored(before, "after remove")
    check(not os.path.exists(CONFIG) and not off_notes() and status() == {
        "config": "none", "enabled": "no", "state": "off"}, "gone")
    direct("after remove")
    box.finish()


def endpoint():
    box = Box()
    box.start()

    section("no such endpoint name")
    Box.put(CONFIG, box.config(endpoint="nowhere.example.test:51820").decode())
    wait("says lookup", 60, lambda: status().get("problem") == "endpoint-lookup"
         and status()["state"] == "failed")
    check(reaches(WEB) is None and reaches(WEB, dev="eth0") is None, "closed")

    section("a config whose DNS server has a local host's address")
    tool("import", "-", data=box.config(endpoint=NAMED, dns="10.7.0.53"))
    connected(40)
    clear()
    check(lookup() == "198.51.100.77", "its DNS through the tunnel: %s" % lookup())
    check(reaches("10.7.0.53") == "10.7.0.2", "the rest to that address stays on the LAN")
    check(not leaks(), "no query on the wire: %s" % leaks()[:5])
    both = rules()
    check(both.count("to 10.7.0.53") == 2 and "10.200.0.1" not in both, both)

    section("no handshake")
    box.server_down()
    tool("import", "-", data=box.config(endpoint=NAMED))
    clear()
    wait("says no handshake", 60, lambda: status().get("problem") == "no-handshake"
         and status()["state"] == "failed")
    check(reaches(WEB) is None and reaches(WEB6) is None, "closed")
    check(not leaks(), "leaks: %s" % leaks()[:8])
    check(lookups() == 0, "an address needs no lookup")
    box.server_up()
    connected(60)
    box.finish()


def netstat(name):
    """A counter of the box's /proc/net/netstat."""
    lines = sh("grep '^TcpExt:' /proc/net/netstat", "box").splitlines()
    return int(dict(zip(lines[0].split(), lines[1].split()))[name])


def stray():
    """A UDP packet from port 53 of an address off the LAN to a port of the lookup's,
    that the box asked nothing."""
    # the router has to know the box's hardware address first: asked for from that address,
    # the box would not say it, and nothing would arrive to be dropped
    reaches("10.7.0.2", ns="router", port=22)
    sh("%s addr add 198.51.100.99/32 dev lo" % IP, "router")
    sh("python3 -I -c \"import socket;s=socket.socket(2,2);s.bind(('198.51.100.99',53));"
       "[s.sendto(b'x',('10.7.0.2',p)) for p in range(61820,61836)]\"", "router")
    time.sleep(0.5)
    sh("%s addr del 198.51.100.99/32 dev lo" % IP, "router")


def public_dns():
    box = Box(nameserver="198.51.100.53")
    check(sh("cat /proc/sys/net/ipv4/conf/eth0/rp_filter", "box").strip() == "2",
          "the path back is checked")
    check(sh("cat /proc/sys/net/ipv4/fwmark_reflect", "box").strip() == "0",
          "no reply takes an arriving packet's mark")
    box.zones["10.7.0.1"] = None            # the router says nothing: only the public one
    box.write_zones()
    before = snapshot()

    section("a name server off the LAN: its answers come in although unrouted")
    box.start()
    check("dns 10.7.0.2 vpn.example.test" in read("/run/e2e/inet.log"), "asked directly")
    all_through("connected by it")

    section("at boot too; only answers to the box's questions are marked")
    box.reboot()
    tool("guard")
    network_up()
    time.sleep(2)
    dropped = netstat("IPReversePathFilter")
    clear()
    stray()
    check(netstat("IPReversePathFilter") >= dropped + 16,
          "packets nothing asked for stay unmarked, and are dropped")
    check(not leaks(), "they draw nothing out: %s" % leaks()[:5])
    box.go_on()
    connected(40)
    stray()
    all_through("after stray packets")
    tool("off")
    service_off()
    restored(before, "after off")
    box.finish()


def overlap():
    box = Box()
    box.server_down()
    box.server_up("10.7.0.200/32,fd00:200::2/128")
    sh("%s route add 10.7.0.200/32 dev wg0" % IP, "inet")

    section("a tunnel address whose prefix covers the LAN")
    tool("import", "-", data=box.config(address="10.7.0.200/24, fd00:200::2/64",
                                        endpoint=NAMED))
    connected(40, source="10.7.0.200")

    def holds(what):
        box.lan_works(what)
        check(lookup() == WEB, "DNS through the tunnel %s: %s" % (what, lookup()))
        clear()
        check(reaches(WEB) == "10.7.0.200", "the internet through the tunnel " + what)
        check(not leaks(), "leaks %s: %s" % (what, leaks()[:5]))

    holds("with the overlap")
    section("the LAN address given again (a new lease)")
    sh("%s addr del 10.7.0.2/24 dev eth0" % IP, "box")
    network_up()
    time.sleep(5)
    holds("after the LAN address came again")
    shown = sh("%s -o addr show dev tern-wg0" % IP, "box")
    check("10.7.0.200/32" in shown and "fd00:200::2/128" in shown, "single hosts: " + shown)
    box.finish()


def holds_on(box, what, seconds=12):
    """The tunnel neither ends nor flaps."""
    pid, index = box.supervisor.process.pid, link_index()
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        check(box.supervisor.running() and box.supervisor.process.pid == pid
              and link_index() == index, "no flap " + what)
        time.sleep(1)
    check(reaches(WEB) == "10.200.0.2", "through " + what)


def restart(box):
    box.new_log()
    box.supervisor.stop_service()
    box.supervisor.start_service()


def storage():
    sh("mkdir -p /storage && mount -t tmpfs -o size=1m tmpfs /storage"
       " && mkdir -p /storage/.config /storage/.cache")
    box = Box()
    box.start()
    wait("handshake kept", 10, lambda: os.path.exists(KEPT))

    section("/storage full: what only records fails, once, and ends nothing")
    os.chmod(CONFIG, 0o644)
    sh("dd if=/dev/zero of=/storage/fill bs=4096 2>/dev/null || true")
    restart(box)
    connected(40)
    wait("says it", 10, lambda: "could not keep the last handshake's time" in read(LOG))
    holds_on(box, "on a full disk")
    check(read(LOG).count("could not keep the last handshake's time") == 1, read(LOG))
    tool("off")
    service_off()
    tool("on")
    connected(40)
    os.unlink("/storage/fill")

    section("/storage read-only")
    box.stop_for_good()         # a running one would mend the mode before the remount
    os.chmod(CONFIG, 0o644)
    sh("mount -o remount,ro /storage")
    box.new_log()
    box.go_on()
    connected(40)
    wait("says it", 10, lambda: "could not keep the last handshake's time" in read(LOG))
    holds_on(box, "on a read-only disk")
    for said in ("could not keep the last handshake's time",
                 "could not protect the config's file"):
        check(read(LOG).count(said) == 1, "%s: %s" % (said, read(LOG)))
    tool("off", expect=1)
    check(status()["enabled"] == "yes", "off can't be kept: still on")
    check(reaches(WEB) == "10.200.0.2", "and through")
    sh("mount -o remount,rw /storage")

    section("the status can't be written either")
    sh("mount --bind %s %s && mount -o remount,bind,ro %s" % (RUN, RUN, RUN))
    wait("says it", 10, lambda: "could not write the status" in read(LOG))
    holds_on(box, "with /run/tern-wireguard read-only")
    check(read(LOG).count("could not write the status") == 1, read(LOG))
    sh("umount %s" % RUN)

    section("the guard closes although it can't note anything")
    box.reboot()
    sh("mount --bind %s %s && mount -o remount,bind,ro %s" % (RUN, RUN, RUN))
    tool("guard")
    network_up()
    time.sleep(2)
    box.closed("after a guard that could write nothing")
    sh("umount %s" % RUN)
    before_off = run_tool("off")
    check(before_off.returncode == 0, "off")
    box.go_on()
    wait("undone without the note", 10, lambda: "table inet tern_wireguard" not in
         sh("nft list tables", "box") and "lookup 200" not in rules())
    direct("after off")
    box.finish()


def shim(name, text):
    """A script the program finds before the real tool: it sets its own PATH, so in
    /usr/sbin."""
    path = "/usr/sbin/" + name
    if os.path.islink(path):
        os.unlink(path)                  # busybox's ip is a link to busybox itself
    Box.put(path, "#!/bin/sh\n" + text)
    os.chmod(path, 0o755)


def rules_group():
    shim("ip", "if [ -e /run/e2e/refuse ]; then case \"$*\" in $(cat /run/e2e/refuse))"
         " exit 2;; esac; fi\nexec /usr/bin/busybox ip \"$@\"\n")
    box = Box()

    def refuse(pattern):
        if pattern:
            Box.put("/run/e2e/refuse", pattern)
        else:
            os.unlink("/run/e2e/refuse")

    def none_without_main(version):
        listed = rules(version)
        check("suppress_prefixlength" not in listed and "95:" not in listed,
              "no tunnel rule without main's (%s): %s" % (version, listed))

    section("main's rule can't be added: no tunnel rule, LAN and SSH work, internet closed")
    refuse("*add*suppress_prefixlength*")
    tool("import", "-", data=box.config())
    wait("says failed", 30, lambda: status().get("problem") == "internal")
    for version in ("-4", "-6"):
        none_without_main(version)
    box.closed("without main's rules")
    refuse(None)
    connected(40)

    section("one family only, and a rule that goes while running")
    refuse("-6*add*suppress_prefixlength*")
    sh("%s -6 rule del pref 94" % IP, "box")
    wait("its tunnel rule goes", 8, lambda: "95:" not in rules("-6"))
    none_without_main("-6")
    check("95:" in rules("-4") and "suppress_prefixlength" in rules("-4"), rules("-4"))
    clear()
    check(reaches("fd00:7::1") == "fd00:7::2", "LAN v6")
    check(reaches(WEB6) is None and reaches(WEB6, dev="eth0") is None, "v6 closed")
    check(reaches(WEB) == "10.200.0.2", "v4 through the tunnel")
    check(not leaks(), "leaks: %s" % leaks()[:8])
    refuse(None)
    wait("back", 15, lambda: "95:" in rules("-6") and reaches(WEB6) == "fd00:200::2")

    section("the same from the guard at boot")
    box.reboot()
    refuse("*add*suppress_prefixlength*")
    tool("guard", expect=1)
    network_up()
    time.sleep(2)
    for version in ("-4", "-6"):
        none_without_main(version)
    box.closed("after a guard without main's rules")
    refuse(None)
    box.go_on()
    connected(40)
    box.finish()


def written():
    """The status file's own time, which the service's loop sets."""
    for line in read(RUN + "/status").splitlines():
        if line.startswith("written="):
            return int(line[8:])
    return None


def quiet():
    shim("wg", "[ -e /run/e2e/no-setconf ] && [ \"$1\" = setconf ] && exit 1\n"
         "[ -e /run/e2e/no-show ] && [ \"$1\" = show ] && exit 1\n"
         "exec /usr/bin/wg \"$@\"\n")
    box = Box()
    # one time server only: its answer is a big step, which one alone doesn't get
    del box.zones["10.200.0.1"]["1.pool.ntp.org"]
    box.write_zones()

    section("a tunnel that can't be raised: tried again now and then, said once")
    Box.put("/run/e2e/no-setconf", "")
    tool("import", "-", data=box.config())
    time.sleep(25)
    check(status().get("problem") == "internal", str(status()))
    check(read(LOG).count("wg did not take the config") == 1, read(LOG)[-2000:])
    box.closed("while it can't be raised")
    os.unlink("/run/e2e/no-setconf")
    connected(40)

    section("a tunnel whose state can't be read isn't called connected")
    wait("connected", 40, lambda: status().get("state") == "connected")
    Box.put("/run/e2e/no-show", "")
    wait("no longer says connected", 14,
         lambda: status()["state"] == "connecting" and "handshake" not in status())
    end = time.monotonic() + 14
    while time.monotonic() < end:
        check(status()["state"] != "connected", str(status()))
        time.sleep(1)
    check(status().get("problem") == "internal", str(status()))
    check(read(LOG).count("could not read the tunnel's last handshake") == 1, "said once")
    os.unlink("/run/e2e/no-show")
    connected(30)

    section("one NTP server doesn't move the clock far")
    wait("says so", 30, lambda: "do not agree on a big step" in read(LOG))
    check("could not set the clock" not in read(LOG), "not set")

    section("connected and idle: what it costs")
    time.sleep(12)
    count, cpu = processes_over(30, box.supervisor.process.pid)
    print("%d processes and threads in 30 s, %.2f CPU s" % (count, cpu))
    check(count <= 45, "%d processes and threads in 30 s" % count)

    section("a tunnel whose name server is silent: the loop, status and off stay prompt")
    box.zones["10.200.0.1"] = None
    box.write_zones()
    restart(box)
    wait("connected", 40, lambda: status().get("state") == "connected")
    seen, gap, last = written(), 0, time.monotonic()
    while time.monotonic() - last < 100:
        now = written()
        if now != seen:
            gap = max(gap, time.monotonic() - last)
            seen, last = now, time.monotonic()
        if "dns 10.200.0.2 3.pool.ntp.org" in read("/run/e2e/inet.log"):
            break
        time.sleep(0.2)
    check("dns 10.200.0.2 3.pool.ntp.org" in read("/run/e2e/inet.log"), "the time was asked")
    check(gap < 5, "the loop was held up for %.1f s" % gap)
    start = time.monotonic()
    status()
    check(time.monotonic() - start < 2, "status")
    start = time.monotonic()
    tool("off")
    service_off()
    check(time.monotonic() - start < 8, "off took %.1f s" % (time.monotonic() - start))
    box.finish()


def lan():
    box = Box()
    # the tunnel's own address and its name server inside the LAN's range
    box.server_down()
    box.server_up("10.7.0.200/32,fd00:200::2/128")
    sh("%s route add 10.7.0.200/32 dev wg0" % IP, "inet")
    # more of a LAN: a small public /24, a global IPv6 /64, and DHCPv6's way (the box's
    # address a single host, the prefix on the link)
    sh("%s addr add 192.0.2.1/24 dev lan0; %s addr add 2001:db8:7::1/64 dev lan0 nodad;"
       "%s addr add 2001:db8:77::1/64 dev lan0 nodad" % ((IP,) * 3), "router")
    sh("%s addr add 192.0.2.2/24 dev eth0; %s addr add 2001:db8:7::2/64 dev eth0 nodad;"
       "%s addr add 2001:db8:77::2/128 dev eth0 nodad;"
       "%s -6 route add 2001:db8:77::/64 dev eth0" % ((IP,) * 4), "box")
    hosts = (("private", "10.7.0.1", "10.7.0.2"),
             ("private v6", "fd00:7::1", "fd00:7::2"),
             ("a small public /24", "192.0.2.1", "192.0.2.2"),
             ("a global /64", "2001:db8:7::1", "2001:db8:7::2"),
             ("a global /64 by DHCPv6", "2001:db8:77::1", "2001:db8:77::2"))

    def lan_ok(what):
        for name, host, own in hosts:
            seen = reaches(host)
            check(seen == own, "to a LAN host, %s, %s: %s" % (name, what, seen))
            check(reaches(host, dev="eth0") == own,
                  "by a socket bound to eth0, %s, %s" % (name, what))
            check(reaches(own, ns="router", port=22) == "ssh",
                  "from a LAN host, %s, %s" % (name, what))
        check(reaches("10.7.0.53") == "10.7.0.2",
              "the LAN host at the tunnel's name server's address " + what)

    def internet_through(what):
        clear()
        check(reaches(WEB) == "10.7.0.200", "through the tunnel " + what)
        check(reaches(WEB, dev="eth0") is None, "bound to eth0 " + what)
        check(not leaks(), "leaks %s: %s" % (what, leaks()[:5]))

    def internet_closed(what):
        clear()
        ways = all_ways()
        check(not any(ways.values()), "closed %s: %s" % (what, ways))
        check(not leaks(), "leaks %s: %s" % (what, leaks()[:5]))

    lan_ok("without a config")
    tool("import", "-", data=box.config(address="10.7.0.200/24, fd00:200::2/64",
                                        endpoint=NAMED, dns="10.7.0.53"))
    connected(40, source="10.7.0.200")

    section("the tunnel up")
    lan_ok("with the tunnel up")
    internet_through("with the tunnel up")
    check(lookup() == "198.51.100.77", "names by the tunnel's server: %s" % lookup())

    section("the endpoint dead")
    box.server_down()
    lan_ok("with the endpoint dead")
    internet_closed("with the endpoint dead")
    box.server_up("10.7.0.200/32,fd00:200::2/128")
    sh("%s route add 10.7.0.200/32 dev wg0" % IP, "inet")
    connected(60, source="10.7.0.200")

    section("after the table was emptied")
    sh("nft flush table inet tern_wireguard", "box")
    lan_ok("with the table empty")
    wait("loaded again", 15, lambda: "reject" in sh("nft list ruleset", "box"))
    lan_ok("after it was loaded again")
    internet_through("after it was loaded again")

    section("routes by the router that cover the whole LAN: it stays direct")
    covering = (("-4", "0.0.0.0/1", "10.7.0.1"), ("-4", "128.0.0.0/1", "10.7.0.1"),
                ("-4", "10.0.0.0/8", "10.7.0.1"), ("-4", "192.0.0.0/8", "10.7.0.1"),
                ("-6", "::/1", "fd00:7::1"), ("-6", "2000::/3", "fd00:7::1"),
                ("-6", "fc00::/7", "fd00:7::1"))
    for version, net, via in covering:
        sh("%s %s route add %s via %s" % (IP, version, net, via), "box")
    wait("taken into the tunnel", 10, lambda: "to 10.0.0.0/8 lookup 200" in rules()
         and "to fc00::/7 lookup 200" in rules("-6"))
    lan_ok("under the router's routes")
    internet_through("under the router's routes")
    box.server_down()
    lan_ok("under the router's routes, the endpoint dead")
    internet_closed("under the router's routes, the endpoint dead")
    for version, net, via in covering:
        sh("%s %s route del %s via %s" % (IP, version, net, via), "box")
    wait("their rules go", 10, lambda: " lookup main suppress_prefixlength 0"
         not in rules().replace("from all lookup main suppress", "")
         and "to 10.0.0.0/8" not in rules())
    lan_ok("once they are gone")
    box.finish()


def wide():
    box = Box()
    sh("%s addr add 198.51.0.1/16 dev lan0; %s addr add 198.51.7.7/32 dev lan0"
       % (IP, IP), "router")
    # a network that says all of 198.51/16 is next door: the internet's hosts among them
    sh("%s addr flush dev eth0 scope global; %s addr add 198.51.0.2/16 dev eth0;"
       "%s route replace default via 198.51.0.1" % ((IP,) * 3), "box")

    def sends(address, sport, dport):
        sh("python3 -I -c \"import socket;s=socket.socket(2,2);"
           "s.setsockopt(1,2,1);s.bind(('',%d))\n"
           "try: s.sendto(b'x',('%s',%d))\nexcept OSError: pass\"" % (sport, address, dport),
           "box")

    def on_wire(address, dport):
        time.sleep(0.5)
        return any(p.get("dst") == address and p.get("dport") == dport for p in sniffed())

    def holds(what, through):
        clear()
        check(reaches(WEB) == through, "an internet host 'on the link' %s: %s"
              % (what, reaches(WEB)))
        check(reaches(WEB, dev="eth0") is None, "nor from a socket bound to eth0 " + what)
        sends(WEB, 4000, 67)                    # not DHCP's client: no way round
        stray = [p for p in leaks() if p.get("dst") != "198.51.0.1"]
        check(not stray, "nothing to it on the wire %s: %s" % (what, stray[:5]))
        check(reaches("198.51.0.1") == "198.51.0.2", "the gateway " + what)
        check(reaches("198.51.0.2", ns="router", port=22) == "ssh",
              "SSH from the gateway " + what)
        for server in ("198.51.0.1", "198.51.7.7"):
            clear()
            sends(server, 68, 67)
            check(on_wire(server, 67), "a DHCP renewal to %s %s" % (server, what))

    tool("import", "-", data=box.config(endpoint=NAMED))
    connected(40)
    section("a public /16 on the link: its hosts through the tunnel, the gateway direct")
    holds("with the tunnel up", "10.200.0.2")
    check("198.51.0.0/16" not in sh("nft list ruleset", "box"), "nor in the nftables chain")

    section("the endpoint dead")
    box.server_down()
    holds("with the endpoint dead", None)
    box.server_up()
    connected(60)

    section("after the table was emptied")
    sh("nft flush table inet tern_wireguard", "box")
    check(reaches(WEB) == "10.200.0.2", "the routes alone keep it in the tunnel")
    wait("loaded again", 15, lambda: "reject" in sh("nft list ruleset", "box"))
    holds("after the table was loaded again", "10.200.0.2")

    section("public routes on the link, as DHCP can push: however small, into the tunnel")
    sh("%s addr flush dev eth0 scope global" % IP, "box")
    network_up()
    for pushed in (["198.51.100.0/24"], ["198.51.100.7/32"],
                   ["0.0.0.0/1", "128.0.0.0/1"]):
        for net in pushed:
            sh("%s route add %s dev eth0" % (IP, net), "box")
        wait("its rule", 10, lambda: "to %s lookup 200" % pushed[0].replace("/32", "")
             in rules())
        clear()
        check(reaches(WEB) == "10.200.0.2", "through the tunnel, pushed %s" % pushed)
        check(reaches(WEB, dev="eth0") is None, "bound to eth0, pushed %s" % pushed)
        check(not leaks(), "leaks, pushed %s: %s" % (pushed, leaks()[:5]))
        box.lan_works("with %s pushed" % pushed)
        for net in pushed:
            sh("%s route del %s dev eth0" % (IP, net), "box")
    box.finish()


GROUPS = {"tunnel": tunnel, "closed": closed, "gap": gap, "boot": boot,
          "files": files, "endpoint": endpoint, "public_dns": public_dns, "overlap": overlap,
          "storage": storage, "rules": rules_group, "quiet": quiet, "lan": lan,
          "wide": wide}


def main():
    if sys.argv[1:] == ["--list"]:
        print(" ".join(GROUPS))
    elif len(sys.argv) == 2 and sys.argv[1] in GROUPS:
        GROUPS[sys.argv[1]]()
    else:
        raise SystemExit("usage: e2e.py %s | --list" % "|".join(GROUPS))


if __name__ == "__main__":
    main()
