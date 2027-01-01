#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-wireguard that need no network and no privileges: the config's parser and
its refusals, the verbs' files, on and off, status, the rules, the nftables text, the DNS
answer and the clock's decision. The tunnel itself is tested in network namespaces
(tests/e2e/run.sh). Self-contained: not installed into the image.

    python3 -I -B packages/tern/tern-wireguard/tests/test_tern_wireguard.py

Prints "all N checks passed".
"""
import base64
import contextlib
import importlib.machinery
import importlib.util
import io
import ipaddress
import os
import stat
import struct
import sys
import tempfile
import time

here = os.path.dirname(os.path.abspath(__file__))
path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    here, "..", "scripts", "tern-wireguard")
loader = importlib.machinery.SourceFileLoader("twg", path)
spec = importlib.util.spec_from_loader("twg", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
m.log = lambda text: None
ok = 0


def check(cond, what):
    global ok
    if not cond:
        raise SystemExit("FAIL: " + str(what))
    ok += 1


def key(n):
    return base64.b64encode(bytes([n]) * 32).decode()


PRIVATE, PUBLIC, PSK = key(1), key(2), key(3)
GOOD = """[Interface]
PrivateKey = %s
Address = 10.0.0.2/32
DNS = 10.0.0.1

[Peer]
PublicKey = %s
AllowedIPs = 0.0.0.0/0
Endpoint = vpn.example.com:51820
""" % (PRIVATE, PUBLIC)


def parse(text):
    return m.parse(text.encode() if isinstance(text, str) else text)


def refused(text, reason, what):
    try:
        parse(text)
    except m.Refused as e:
        check(e.args[0] == reason, "%s: %s, not %s" % (what, e.args[0], reason))
        return
    check(False, what + ": taken")


# --- the parser ---
c = parse(GOOD)
check(c.private_key == PRIVATE and c.public_key == PUBLIC and c.preshared_key is None, "keys")
check(c.endpoint == "vpn.example.com:51820", c.endpoint)
check(c.mtu == 1420 and c.keepalive == 25, "defaults")
check(c.dns == ["10.0.0.1"] and c.dns_servers() == ["10.0.0.1"], "dns")
check(not c.ipv6 and c.tunnel_routes(4) == ["default"] and c.tunnel_routes(6) == [], "v4")

mixed = ("\ufeff# a comment\r\n[interface]\r\n  privatekey=%s   # mine\r\n"
         "ADDRESS = 10.0.0.2/32, fd00::2/128\r\nAddress=10.0.0.3\r\n"
         "DNS = 10.0.0.1, fd00::1\r\ndns = lan.example.com\r\nMTU = 1280\r\n"
         "PostUp = iptables -A x; echo '#'\r\nPreDown = true\r\nPostUp = again\r\n"
         "Table = off\r\nSaveConfig = true\r\nFwMark = 7\r\nListenPort = 4000\r\n\r\n"
         "[PEER]\r\nPublicKey = %s\r\nPresharedKey = %s\r\n"
         "AllowedIPs = 0.0.0.0/1\r\nAllowedIPs = 128.0.0.0/1, ::/0\r\n"
         "Endpoint = [2001:db8::1]:443\r\nPersistentKeepalive = 15\r\n"
         % (PRIVATE, PUBLIC, PSK))
c = parse(mixed.encode("utf-8"))
check([str(a) for a in c.addresses] == ["10.0.0.2/32", "fd00::2/128", "10.0.0.3/32"], "addresses")
check(c.dns == ["10.0.0.1", "fd00::1"] and c.search == ["lan.example.com"], "dns and search")
check(c.dns_servers() == ["10.0.0.1", "fd00::1"], "v6 dns with a v6 tunnel")
check(c.mtu == 1280 and c.keepalive == 15 and c.listen_port == 4000, "numbers")
check(c.preshared_key == PSK and c.endpoint == "[2001:db8::1]:443", "psk, v6 endpoint")
check(c.ignored == ["PostUp", "PreDown", "Table", "SaveConfig", "FwMark"], c.ignored)
check(c.ipv6 and c.tunnel_routes(6) == ["default"], "v6 tunnel")
check("iptables" not in m.wg_config(c, "192.0.2.1"), "no commands to wg")
w = m.wg_config(c, "2001:db8::1")
check("Endpoint = [2001:db8::1]:443\n" in w and "FwMark = 51820\n" in w
      and "PresharedKey = " + PSK in w and "Address" not in w and "DNS" not in w, "wg's")

c = parse(GOOD.replace("DNS = 10.0.0.1\n", ""))
check(c.dns_servers() == ["1.1.1.1", "9.9.9.9"], "no dns: public ones, not the router's")
c = parse(GOOD.replace("DNS = 10.0.0.1", "DNS = fd00::1"))
check(c.dns_servers() == ["1.1.1.1", "9.9.9.9"], "only v6 dns and no v6 tunnel")
for keepalive in ("off", "0"):
    check(parse(GOOD + "PersistentKeepalive = %s\n" % keepalive).keepalive == 25, keepalive)
c = parse(GOOD.replace("0.0.0.0/0", "0.0.0.0/0, fd00:1::/64").replace(
    "10.0.0.2/32", "10.0.0.2/32, fd00::2/128"))
check(c.tunnel_routes(6) == ["fd00:1::/64"], "part of v6")
check(parse(GOOD.replace("vpn.example.com", "192.0.2.7")).host == "192.0.2.7", "v4 endpoint")

# one limit with the core (tern-api's WIREGUARD_CONFIG_MAX), itself still taken
LARGEST = GOOD + "#" * (64 * 1024 - len(GOOD))
check(len(LARGEST) == 65536 and parse(LARGEST).public_key == PUBLIC, "64 KiB taken")
refused(LARGEST + "#", "too-big", "one byte more")
refused(b"\xff\xfe\x00", "not-a-config", "binary")
refused(GOOD + "\0", "not-a-config", "nul")
refused("", "not-a-config", "empty")
refused("hello\n", "not-a-config", "prose")
refused("PrivateKey = x\n" + GOOD, "not-a-config", "before a section")
refused(GOOD + "[Interface]\n", "not-a-config", "two interfaces")
refused(GOOD.replace("[Interface]", "[Other]"), "not-a-config", "a strange section")
refused(GOOD.replace(PRIVATE, "short"), "bad-private-key", "private key")
refused(GOOD.replace("PrivateKey = %s\n" % PRIVATE, ""), "bad-private-key", "no private key")
refused(GOOD.replace(PRIVATE, "!" * 43 + "="), "bad-private-key", "not base64")
refused(GOOD.replace("10.0.0.2/32", "10.0.0.300"), "bad-address", "address")
refused(GOOD.replace("Address = 10.0.0.2/32\n", ""), "bad-address", "no address")
refused(GOOD.replace("10.0.0.2/32", "fd00::2"), "bad-address", "only v6")
refused(GOOD.split("[Peer]")[0], "no-peer", "no peer")
refused(GOOD + "[Peer]\n", "many-peers", "two peers")
refused(GOOD.replace(PUBLIC, "x"), "bad-public-key", "public key")
refused(GOOD + "PresharedKey = x\n", "bad-preshared-key", "psk")
for bad in ("", "vpn.example.com", "vpn.example.com:0", "vpn.example.com:65536",
            "2001:db8::1:51820", "a b$:1", "999.1.1.1:1", "[zz]:1", ":51820",
            "-x.example.com:1", "$(reboot):1"):
    refused(GOOD.replace("vpn.example.com:51820", bad), "bad-endpoint", "endpoint " + bad)
for bad in ("10.0.0.0/8", "0.0.0.0/1", "::/0", "128.0.0.0/1, 10.0.0.0/8", ""):
    refused(GOOD.replace("0.0.0.0/0", bad), "not-all-traffic", "allowed " + bad)
refused(GOOD.replace("0.0.0.0/0", "everything"), "bad-value", "allowed ips")
refused(GOOD.replace("10.0.0.1", "10.0.0.999"), "bad-value", "dns")
refused(GOOD.replace("DNS = 10.0.0.1", "DNS = a;b"), "bad-value", "dns domain")
refused(GOOD.replace("DNS = 10.0.0.1", "MTU = 9"), "bad-value", "mtu")
refused(GOOD.replace("DNS = 10.0.0.1", "Jc = 4"), "bad-value", "an unknown key")
refused(GOOD + "PersistentKeepalive = x\n", "bad-value", "keepalive")

# --- files, the verbs, status ---
with tempfile.TemporaryDirectory() as d:
    m.CONFIG = os.path.join(d, "config", "tern-wireguard.conf")
    m.CACHE = os.path.join(d, "cache")
    m.RUN = os.path.join(d, "run")
    calls = []
    m.systemctl_restart = lambda: calls.append(1) or 0

    def verb(*args, stdin=b""):
        old = sys.stdin
        sys.stdin = io.TextIOWrapper(io.BytesIO(stdin))
        out, err = io.StringIO(), io.StringIO()
        try:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = m.main(["tern-wireguard"] + list(args))
        finally:
            sys.stdin = old
        return code, out.getvalue(), err.getvalue()

    def status():
        return dict(l.split("=", 1) for l in m.status_lines())

    check(status() == {"config": "none", "enabled": "no", "state": "off"}, status())
    check(verb("on")[0] == 1 and not calls, "on without a config")
    code, _, err = verb("import", "-", stdin=GOOD.replace("0.0.0.0/0", "10.0.0.0/8").encode())
    check(code == 3 and err == "tern-wireguard: refused: not-all-traffic\n", (code, err))
    check(not os.path.exists(m.CONFIG) and not calls, "refused: nothing changed")
    code, _, err = verb("import", "-", stdin=b"x" * 70000)
    check(code == 3 and "too-big" in err, err)
    code, _, err = verb("import", "-", stdin=(LARGEST + "#").encode())
    check(code == 3 and "too-big" in err and not os.path.exists(m.CONFIG), err)
    check(verb("import", "-", stdin=LARGEST.encode())[0] == 0, "64 KiB imported")
    check(m.read_file(m.CONFIG) == LARGEST.encode() and status()["config"] == "ok",
          "and kept and read whole")
    check(verb("remove")[0] == 0, "removed")
    calls.clear()

    code, out, err = verb("import", "-", stdin=GOOD.encode())
    check(code == 0 and len(calls) == 1 and PRIVATE not in out + err, "imported")
    check(open(m.CONFIG).read() == GOOD, "kept as given")
    check(stat.S_IMODE(os.stat(m.CONFIG).st_mode) == 0o600, "0600")
    check(os.listdir(os.path.dirname(m.CONFIG)) == ["tern-wireguard.conf"], "no leftovers")
    s = status()
    check(s == {"config": "ok", "enabled": "yes", "state": "connecting",
                "endpoint": "vpn.example.com:51820"}, s)

    source = os.path.join(d, "given.conf")
    with open(source, "w") as f:
        f.write(GOOD + "")
    check(verb("import", source)[0] == 0, "from a file")
    check(verb("import", os.path.join(d, "nothing"))[0] == 1, "no such file")

    # the service's status file
    data = m.read_file(m.CONFIG)
    seen = m.digest(data)
    m.write_status(state="connected", seen=seen, endpoint="vpn.example.com:51820",
                   handshake_at="%.0f" % (time.monotonic() - 7))
    s = status()
    check(s["state"] == "connected" and 6 <= int(s["handshake"]) <= 9, s)
    check("problem" not in s, s)
    m.write_status(state="failed", problem="endpoint-lookup", seen=seen)
    s = status()
    check(s["state"] == "failed" and s["problem"] == "endpoint-lookup", s)
    m.write_status(state="connected", seen="another")
    check(status()["state"] == "connecting", "a status of an earlier config")
    with open(m.status_path(), "w") as f:
        f.write("state=connected\nseen=%s\nwritten=%d\n" % (seen, time.monotonic() - 1000))
    s = status()
    check(s["state"] == "failed" and s["problem"] == "internal", "a stuck service")
    text = "\n".join(m.status_lines())
    check(PRIVATE not in text and PUBLIC not in text, "no keys")

    # off keeps the config; a different one turns it on again; the same stays off
    check(verb("off")[0] == 0 and os.path.exists(m.CONFIG), "off")
    s = status()
    check(s == {"config": "ok", "enabled": "no", "state": "off",
                "endpoint": "vpn.example.com:51820"}, s)
    with open(m.CONFIG, "w") as f:
        f.write(GOOD)
    check(status()["enabled"] == "no", "the same config copied again stays off")
    with open(m.CONFIG, "w") as f:
        f.write("half a fi")
    s = status()
    check(s["enabled"] == "no" and s["config"] == "invalid" and s["reason"] == "not-a-config", s)
    with open(m.CONFIG, "w") as f:
        f.write(GOOD.replace("51820", "51821"))
    check(status()["enabled"] == "yes", "a different config is on")
    check(m.off_notes(), "status changes nothing")
    m.drop_stale_notes()                    # as the service does, once it is on
    check(not m.off_notes(), "once on, off's note goes")
    with open(m.CONFIG, "w") as f:
        f.write(GOOD.replace("0.0.0.0/0", "10.0.0.0/8"))
    s = status()
    check(s["enabled"] == "yes" and s["reason"] == "not-all-traffic",
          "off, another file, then a broken one: still on")
    with open(m.CONFIG, "w") as f:
        f.write(GOOD)
    check(status()["enabled"] == "yes", "and back to the one that was off: on")
    check(verb("off")[0] == 0, "off")
    m.drop_stale_notes()
    check(len(m.off_notes()) == 1 and status()["enabled"] == "no",
          "the note of the file as it is stays")
    with open(m.CONFIG, "w") as f:
        f.write(GOOD.replace("0.0.0.0/0", "10.0.0.0/8"))
    check(status()["enabled"] == "no", "off, then a broken file: still off")
    check(verb("off")[0] == 0 and status()["enabled"] == "no", "a broken one switched off")
    check(verb("on")[0] == 0 and status()["enabled"] == "yes", "on")
    check(verb("import", "-", stdin=GOOD.encode())[0] == 0, "import")
    check(verb("off")[0] == 0, "off")
    check(verb("import", "-", stdin=GOOD.encode())[0] == 0 and status()["enabled"] == "yes",
          "importing the config that is off turns it on")
    with open(m.CONFIG, "w") as f:
        f.write(mixed)
    check(status()["ignored"] == "PostUp,PreDown,Table,SaveConfig,FwMark", status())
    check(verb("remove")[0] == 0 and not os.path.exists(m.CONFIG), "remove")
    check(status() == {"config": "none", "enabled": "no", "state": "off"}, status())
    check(verb("remove")[0] == 0 and verb("off")[0] == 0, "again, nothing there")

    for args in ((), ("status", "x"), ("import",), ("frobnicate",)):
        check(verb(*args)[0] == 2, args)
    code, out, _ = verb("--help")
    check(code == 0 and "import" in out and "[Interface]" in out, "help")

    # the clock: only forward, only when behind, only just past
    t = 1_800_000_000
    check(m.clock_target(t - 4_000_000, t) == t + 1, "47 days behind")
    check(m.clock_target(t, t) == t + 1, "at the same second")
    check(m.clock_target(t + 1, t) is None, "later already")
    check(m.clock_target(t + 10 ** 7, t) is None, "never back")
    check(m.clock_target(t, None) is None, "no handshake yet")
    check(m.clock_target(0, 5) is None and m.clock_target(0, 10 ** 12) is None, "nonsense")

    check(m.handshakes() == {}, "none kept")
    m.keep_handshake("a", 1_800_000_000)
    m.keep_handshake("b", 1_800_000_100.7)
    check(m.handshakes() == {"a": 1_800_000_000, "b": 1_800_000_100}, m.handshakes())
    for i in range(20):
        m.keep_handshake("k%d" % i, t)
    check(len(m.handshakes()) == 8 and "k19" in m.handshakes(), "a few kept")
    with open(os.path.join(m.CACHE, "handshake"), "w") as f:
        f.write("{rubbish")
    check(m.handshakes() == {}, "a broken file")
    c = parse(GOOD)
    check(m.server_key(c) != m.server_key(parse(GOOD.replace(PUBLIC, key(9)))), "per server")

# --- the network's side, as text ---
addresses = """1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever
2: eth0    inet 192.0.2.5/24 brd 192.0.2.255 scope global eth0\\       valid_lft
2: eth0    inet6 fe80::1/64 scope link \\       valid_lft
3: tern-wg0    inet 10.0.0.2/32 scope global tern-wg0\\       valid_lft
4: veth0@if3    inet 100.64.1.2/10 scope global veth0"""
nets = [str(n) for n in m.parse_addresses(addresses)]
check(nets == ["192.0.2.0/24", "fe80::/64", "100.64.0.0/10"], nets)
routes = """default via 192.0.2.1 dev eth0 
192.0.2.0/24 dev eth0 scope link  src 192.0.2.5 
8.8.8.8 via 192.0.2.1 dev eth0 
172.20.0.0/16 via 192.0.2.254 dev eth0 
192.0.2.1 dev eth0 scope link 
default dev tern-wg0 scope link"""
defaults, routed, onlink = m.parse_routes(routes)
check(defaults == [("192.0.2.1", "eth0")], defaults)
check([str(n) for n in routed] == ["8.8.8.8/32", "172.20.0.0/16"], routed)
check([str(n) for n in onlink] == ["192.0.2.0/24", "192.0.2.1/32"], onlink)
check(m.parse_routes("unreachable default dev lo metric 1\nfd00::/64 dev eth0 metric 2\n"
                     "nexthop via fe80::1 dev eth0 weight 1")
      == ([], [], [ipaddress.ip_network("fd00::/64")]), "lo, nexthop lines")

network = m.Network(m.parse_addresses(addresses), defaults, routed, onlink)
c = parse(GOOD)
rules = m.desired_rules(4, network)
check((m.PREF_MARK, "fwmark 0xca6c lookup main") in rules, rules)
check((m.PREF_MAIN, "lookup main suppress_prefixlength 0") in rules
      and (m.PREF_TUNNEL, "lookup 200") in rules, rules)
for to in ("8.8.8.8", "172.20.0.0/16"):
    check((m.PREF_ROUTED, "to %s lookup 200" % to) in rules, to)
check((m.PREF_MULTICAST, "to 224.0.0.0/4 lookup main") in rules, "multicast")
check(not any(p == m.PREF_LOCAL for p, _ in rules), "a plain network: no rule for it")
six = m.desired_rules(6, network)
check({p for p, _ in six} == {m.PREF_MARK, m.PREF_MAIN, m.PREF_TUNNEL}, six)
check({r for p, r in rules if p == m.PREF_NO_LAN}
      == {"to 192.0.2.0/24 lookup main unreachable", "to 100.64.0.0/10 lookup main unreachable"}, rules)
check(m.PREF_MAIN < m.PREF_NO_LAN < m.PREF_TUNNEL, "after main's, before the tunnel's")
check(m.dns_wanted(4, c) == ["10.0.0.1"] and m.dns_wanted(6, c) == [], "dns by port")
check(m.dns_wanted(4, None) == ["1.1.1.1", "9.9.9.9"], "without a config")

# the port rule, as the kernel reads it
message = m.port_rule("10.0.0.1", 17)
length, kind, flags = struct.unpack("=IHH", message[:8])
check(length == len(message) and kind == 32 and flags == 0x605, "RTM_NEWRULE")
check(message[16:28] == struct.pack("=8BI", 2, 32, 0, 0, 200, 0, 0, 1, 0), "the header")
attributes, at = {}, 28
while at < len(message):
    size, name = struct.unpack("=HH", message[at:at + 4])
    attributes[name] = message[at + 4:at + size]
    at += size + (-size % 4)
check(attributes == {1: bytes([10, 0, 0, 1]), 6: struct.pack("=I", m.PREF_DNS),
                     22: b"\x11", 24: struct.pack("=HH", 53, 53)}, attributes)

# DHCP's: no address, both ports, the main table
message = m.dhcp_rule()
check(struct.unpack("=IHH", message[:8]) == (len(message), 32, 0x605), "RTM_NEWRULE")
check(message[16:28] == struct.pack("=8BI", 2, 0, 0, 0, 254, 0, 0, 1, 0), "main, any address")
attributes, at = {}, 28
while at < len(message):
    size, name = struct.unpack("=HH", message[at:at + 4])
    attributes[name] = message[at + 4:at + size]
    at += size + (-size % 4)
check(attributes == {6: struct.pack("=I", m.PREF_DHCP), 22: b"\x11",
                     23: struct.pack("=HH", 68, 68), 24: struct.pack("=HH", 67, 67)},
      attributes)

text = m.ruleset(network)
check("192.0.2.0/24" in text and "100.64.0.0/10" in text, "the box's own subnets")
check(text.index("th dport { 53, 853 } reject") < text.index("ip daddr {"), "no dns to the LAN")
check(text.index("meta mark 0xca6c accept") < text.index("th dport { 53"), "but ours")
huge = m.ruleset(m.Network([ipaddress.ip_network("0.0.0.0/1")]))
check("0.0.0.0/1" not in huge, "a subnet of half of everything is not local")


# --- what of the network's claims is local ---
def nets(*texts):
    return [ipaddress.ip_network(t) for t in texts]


def claims(subnets=(), onlink=(), routed=(), gateways=()):
    network = m.Network(nets(*subnets), [(g, "eth0") for g in gateways], nets(*routed),
                        nets(*onlink))
    local, away = m.local_and_away(network)
    return network, {str(n) for n in local}, {str(n) for n in away}


def lan_of(network, address):
    """Whether the nftables chain lets this address out beside the tunnel."""
    a = ipaddress.ip_address(address)
    line = [x for x in m.ruleset(network).splitlines()
            if x.strip().startswith("ip%s daddr {" % ("" if a.version == 4 else "6"))][0]
    return any(a in n for n in nets(*line.split("{")[1].split("}")[0].strip().split(", ")))


# private ones, whatever their size; public ones only small and the box's own
for subnet in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16",
               "100.64.0.0/10", "fe80::/64", "fc00::/7", "fd00:7::/48", "198.51.100.0/24",
               "198.51.100.64/30", "2001:db8:1:2::/64", "2001:db8:1:2::5/128"):
    _, local, away = claims([subnet], [subnet])
    check(subnet in local and not away, (subnet, local, away))
for subnet in ("198.51.0.0/23", "198.51.0.0/16", "8.0.0.0/8", "0.0.0.0/1",
               "2001:db8:1::/63", "2001:db8::/32", "2000::/3"):
    network, local, away = claims([subnet], [subnet], gateways=["198.51.0.1"])
    check(away == {subnet} and subnet not in local, (subnet, local, away))
    check(not lan_of(network, str(nets(subnet)[0][77])), "not out beside the tunnel " + subnet)
    version = nets(subnet)[0].version
    check((m.PREF_ROUTED, "to %s lookup 200" % subnet) in m.desired_rules(version, network),
          "into the tunnel " + subnet)

# the gateway and, by a rule of its own, DHCP stay direct on such a network
network, local, away = claims(["198.51.0.0/16"], ["198.51.0.0/16"], gateways=["198.51.0.1"])
check(local == {"198.51.0.1/32"} and lan_of(network, "198.51.0.1"), local)
check(not lan_of(network, "198.51.0.2"), "only the gateway")
rules = m.desired_rules(4, network)
check((m.PREF_LOCAL, "to 198.51.0.1 lookup main suppress_prefixlength 0") in rules, rules)
check(m.PREF_LOCAL < m.PREF_ROUTED < m.PREF_MAIN and m.PREF_DNS < m.PREF_LOCAL
      and m.PREF_MARK < m.PREF_DNS, "the order")

# public routes on the link that no address of the box is in (DHCP's option 121, a router
# advertisement's prefix) take the tunnel, however small; private ones stay
network, local, away = claims(["192.168.1.0/24"], ["192.168.1.0/24", "198.51.100.0/24",
                                                   "203.0.113.9/32", "192.168.2.0/24"])
check(away == {"198.51.100.0/24", "203.0.113.9/32"} and "192.168.2.0/24" in local, away)
check(not lan_of(network, "198.51.100.7") and lan_of(network, "192.168.2.1"), "nft agrees")
# nor does a small one inside a large public subnet of the box's
_, local, away = claims(["8.0.0.0/8"], ["8.0.0.0/8", "8.8.8.0/24"])
check(away == {"8.0.0.0/8", "8.8.8.0/24"}, (local, away))
# DHCPv6: the box's address a single host, the prefix on the link
network, local, away = claims(["2001:db8:77::2/128"],
                              ["2001:db8:77::/64", "2001:db8:88::/64"])
check("2001:db8:77::/64" in local and away == {"2001:db8:88::/64"}, (local, away))
check(lan_of(network, "2001:db8:77::1") and not lan_of(network, "2001:db8:88::1"), "v6")

# a mask too wide for a private network (/8 on 192.168): the private part stays
network, local, away = claims(["192.0.0.0/8"], ["192.0.0.0/8"])
check(away == {"192.0.0.0/8"} and "192.168.0.0/16" in local, (local, away))
check((m.PREF_LOCAL, "to 192.168.0.0/16 lookup main suppress_prefixlength 0")
      in m.desired_rules(4, network), "and before the rule for the whole")
check(lan_of(network, "192.168.1.1") and not lan_of(network, "192.0.2.1"), "nft too")

# routes by a router that cover the LAN (both halves of everything, all of 10/8): the LAN
# and the gateway have their rules first
for covering in (("0.0.0.0/1", "128.0.0.0/1"), ("10.0.0.0/8",)):
    network, local, away = claims(["10.7.0.0/24"], ["10.7.0.0/24"], covering, ["10.7.0.1"])
    rules = m.desired_rules(4, network)
    check(away == set(covering), away)
    check({r for p, r in rules if p == m.PREF_LOCAL} == {
        "to 10.7.0.0/24 lookup main suppress_prefixlength 0",
        "to 10.7.0.1 lookup main suppress_prefixlength 0"}, rules)
    check(lan_of(network, "10.7.0.9") and not lan_of(network, "8.8.8.8"), "nft")
# a route that covers none of it adds no such rule
network, _, _ = claims(["10.7.0.0/24"], ["10.7.0.0/24"], ["172.20.0.0/16"])
check(not any(p == m.PREF_LOCAL for p, _ in m.desired_rules(4, network)), "no need")
check(claims(gateways=["", "inet6"])[1] == set(), "a route without a gateway's address")

# --- the table is loaded again when it isn't as it was loaded ---
real_run = m.run
kernel = {"table": None, "loads": 0, "shown": 0, "unsteady": False, "refuse": False}


def fake_nft(args, data=None):
    if args == ["nft", "-f", "-"]:
        if kernel["refuse"]:
            return 1, ""
        kernel["table"], kernel["loads"] = data.decode(), kernel["loads"] + 1
        return 0, ""
    check(args == ["nft", "-s", "list", "table", "inet", m.NFT_TABLE], args)
    kernel["shown"] += 1
    if kernel["table"] is None:
        return 1, ""
    return 0, kernel["table"] + ("  # %d\n" % kernel["shown"] if kernel["unsteady"] else "")


m.run = fake_nft
loaded = m.put_table("a {\n  b\n}\n", None)
check(loaded and kernel["loads"] == 1, "loaded")
for _ in range(5):
    loaded = m.put_table("a {\n  b\n}\n", loaded)
check(kernel["loads"] == 1, "as it was: left alone")
for altered in ("a {\n}\n", "a {\n  accept\n  b\n}\n", None):   # emptied, altered, gone
    kernel["table"] = altered
    before = kernel["loads"]
    loaded = m.put_table("a {\n  b\n}\n", loaded)
    check(kernel["loads"] == before + 1 and kernel["table"] == "a {\n  b\n}\n", altered)
    loaded = m.put_table("a {\n  b\n}\n", loaded)
    check(kernel["loads"] == before + 1 and loaded.changed == 0, "once: " + str(altered))
loaded = m.put_table("another\n", loaded)
check(kernel["table"] == "another\n", "a new text")
# a listing that is another one every time: not loaded at every look
kernel["unsteady"], kernel["loads"] = True, 0
loaded = m.put_table("another\n", None)
for _ in range(50):
    loaded = m.put_table("another\n", loaded)
check(kernel["loads"] == 1 + m.NFT_CHANGED, kernel["loads"])
loaded.at -= m.NFT_AGAIN
loaded = m.put_table("another\n", m.put_table("another\n", loaded))
check(kernel["loads"] == 2 + m.NFT_CHANGED, "again after a while: %d" % kernel["loads"])
kernel["table"] = None
loaded = m.put_table("another\n", loaded)
check(kernel["table"] == "another\n", "a table that is gone is loaded at once")
kernel["refuse"], kernel["table"] = True, None
check(m.put_table("another\n", loaded) is None, "a failed load is told")
m.run = real_run

check(m.outside_nameservers(m.Network(gateways=[("192.0.2.1", "eth0")]))[-2:]
      == ["1.1.1.1", "9.9.9.9"], "fallbacks")

# --- the lookup ---
q = m.dns_question("vpn.example.com", 1, 0x1234)
check(q[12:] == b"\x03vpn\x07example\x03com\x00\x00\x01\x00\x01", q)
reply = struct.pack("!HHHHHH", 0x1234, 0x8180, 1, 2, 0, 0) + q[12:]
reply += b"\xc0\x0c" + struct.pack("!HHIH", 5, 1, 60, 2) + b"\xc0\x0c"
reply += b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + bytes([192, 0, 2, 9])
check(m.dns_answer(reply, 0x1234, 1) == ["192.0.2.9"], "an answer past a CNAME")
for bad in (reply[:11], reply[:40], b"\x00\x00" + reply[2:],
            reply[:2] + b"\x81\x83" + reply[4:]):
    try:
        m.dns_answer(bad, 0x1234, 1)
        check(False, "a bad answer taken")
    except ValueError:
        check(True, "bad answer refused")
asked = []


def query(name, qtype, server):
    asked.append((name, qtype, server))
    if server == "192.0.2.1":
        raise OSError("down")
    return ["203.0.113.5"] if server == "1.1.1.1" else []


m.CONNMAN_RESOLV = "/nonexistent"
net = m.Network(gateways=[("192.0.2.1", "eth0")])
check(m.resolve_endpoint("vpn.example.com", net, query) == "203.0.113.5", asked)
check([a[2] for a in asked] == ["192.0.2.1", "1.1.1.1"], asked)
asked.clear()
check(m.resolve_endpoint("192.0.2.7", net, query) == "192.0.2.7" and not asked, "literal")


# --- a full or read-only storage ends nothing ---
said = []
m.log = said.append
with tempfile.TemporaryDirectory() as d:
    def no_space(fd, data):
        raise OSError(28, "No space left on device")

    real_write, os.write = os.write, no_space
    target = os.path.join(d, "kept")
    try:
        for _ in range(3):
            check(not m.quietly("keep it", lambda: m.write_file(target, b"x", 0o600)), "full")
    finally:
        os.write = real_write
    check(os.listdir(d) == [] and len(said) == 1, ("no leftovers, said once", said))
    check(m.quietly("keep it", lambda: m.write_file(target, b"x", 0o600)), "room again")
    os.write = no_space
    try:
        m.quietly("keep it", lambda: m.write_file(target, b"y", 0o600))
    finally:
        os.write = real_write
    check(len(said) == 2 and open(target, "rb").read() == b"x", "said again; the old kept")
m.log = lambda text: None

# --- the tunnel's rule only once main's is in ---
real_ip, real_current, real_port = m.ip, m.current_rules, m.add_port_rule
real_dhcp = m.add_dhcp_rule
m.add_port_rule = lambda address, protocol: True
m.add_dhcp_rule = lambda: True
for version in (4, 6):
    for refuse in (True, False):
        for had_tunnel in (True, False):
            done = []

            def fake_ip(v, *args):
                done.append(args)
                return (2 if refuse and "suppress_prefixlength" in args else 0), ""

            m.ip = fake_ip
            m.current_rules = lambda v: [(m.PREF_TUNNEL, "lookup 200")] if had_tunnel else []
            good = m.apply_rules(version, m.Network(), None)
            added = [int(a[3]) for a in done if a[:2] == ("rule", "add")]
            gone = [int(a[3]) for a in done if a[:2] == ("rule", "del")]
            case = (version, refuse, had_tunnel, done)
            check(good != refuse, case)
            tunnel = m.PREF_TUNNEL
            if refuse:
                check(tunnel not in added and (tunnel in gone) == had_tunnel, case)
            else:
                check((tunnel in added) != had_tunnel and tunnel not in gone, case)
                check(added.index(m.PREF_MAIN)
                      < (added.index(tunnel) if tunnel in added else 99), case)

# --- the local network's rule before the one that covers it, or neither ---
covered = m.Network(nets("10.7.0.0/24"), [], nets("10.0.0.0/8"))
for refuse in (True, False):
    done = []

    def fake_ip(v, *args):
        done.append(args)
        return (2 if refuse and "10.7.0.0/24" in args else 0), ""

    m.ip = fake_ip
    m.current_rules = lambda v: []
    good = m.apply_rules(4, covered, None)
    added = [int(a[3]) for a in done if a[:2] == ("rule", "add")]
    check(good != refuse and (m.PREF_ROUTED in added) != refuse, (refuse, done))
    if not refuse:
        check(added.index(m.PREF_LOCAL) < added.index(m.PREF_ROUTED), done)

# --- the box's own subnets: never into the tunnel while the box has no address there ---
here = m.Network(nets("10.7.0.0/24"), [("10.7.0.1", "eth0")], [], nets("10.7.0.0/24"))
moved = m.Network(nets("10.8.0.0/24"), [("10.8.0.1", "eth0")], [], nets("10.8.0.0/24"))
state = []


def kernel_ip(v, *args):
    """Keeps the rules as the kernel would; main's refused while `state` says so."""
    if args[:2] == ("rule", "add"):
        if refuse_main and int(args[3]) == m.PREF_MAIN:
            return 2, ""
        check("unreachable" not in args or args[-2] == "type", "busybox's words: %s" % (args,))
        state.append((int(args[3]), " ".join(args[4:]).replace("type ", "")))
    elif args[:2] == ("rule", "del"):
        gone = [r for r in state if r[0] == int(args[3])
                and (len(args) == 4
                     or r[1] == " ".join(args[4:]).replace("type ", ""))]
        if gone:
            state.remove(gone[0])
    return 0, ""


def no_lan():
    return [r for p, r in state if p == m.PREF_NO_LAN]


m.ip, m.current_rules, refuse_main = kernel_ip, lambda v: list(state), False
m.apply_rules(4, here, None)
check(no_lan() == ["to 10.7.0.0/24 lookup main unreachable"], state)
m.apply_rules(4, m.Network(), None)
check(no_lan() == ["to 10.7.0.0/24 lookup main unreachable"], "kept while there is no address")
m.apply_rules(4, moved, None)
check(no_lan() == ["to 10.8.0.0/24 lookup main unreachable"], "another network: its own")
state[:], refuse_main = [(m.PREF_NO_LAN, "to 10.7.0.0/24 lookup main unreachable")], True
m.apply_rules(4, here, None)
check(not no_lan(), "without main's rule it would close the local network")
refuse_main = False

# --- DHCP's rule: by netlink only, once, never by ip (which knows no ports) ---
asked_for = []
m.add_dhcp_rule = lambda: asked_for.append(1) or True
for have, want_add, want_del in (([], 1, 0), ([(m.PREF_DHCP, "lookup main")], 0, 0),
                                 ([(m.PREF_DHCP, "lookup main")] * 2, 1, 2)):
    done, asked_for[:] = [], []
    m.ip = lambda v, *args: (done.append(args) or (0, ""))
    m.current_rules = lambda v: list(have)
    for version in (4, 6):
        m.apply_rules(version, m.Network(), None)
    check(len(asked_for) == want_add, (have, asked_for))
    check(sum(a[:4] == ("rule", "del", "pref", str(m.PREF_DHCP)) for a in done)
          == want_del, (have, done))
    check(not any(a[:4] == ("rule", "add", "pref", str(m.PREF_DHCP)) for a in done), done)
m.ip, m.current_rules, m.add_port_rule = real_ip, real_current, real_port
m.add_dhcp_rule = real_dhcp

# --- a handshake that can't be read ---
with tempfile.TemporaryDirectory() as d:
    m.CACHE = d
    now = time.time()
    wg = {"code": 0, "when": int(now) - 2}
    real_present = m.link_present
    m.link_present = lambda: True
    m.run = lambda args, data=None: (wg["code"], "key\t%d\n" % wg["when"])
    service = m.Service()
    service.raised = True
    check(service.watch_handshake(), "connected")

    def look():
        if service.handshake_read is not None:
            service.handshake_read -= m.FULL_EVERY
        return service.watch_handshake()

    wg["code"] = 1
    check(not look() and service.unread, "no answer: not connected, at once")
    check(not service.watch_handshake(), "nor between two questions")
    wg["code"] = 0
    check(look() and not service.unread, "answered again, a fresh handshake: connected")
    # it has grown old meanwhile: a look without an answer must not make it new
    wg["code"] = 1
    check(not look(), "no answer")
    service.handshake_at -= 1000
    wg["code"] = 0
    check(not look(), "the same old handshake is still old")
    # none was ever read, and the first one read is old
    service = m.Service()
    service.raised = True
    wg["code"] = 1
    check(not look(), "no answer")
    wg["code"], wg["when"] = 0, int(now) - 1000
    check(not look(), "an old one, first read after a failure, is old")
    # (a clock that jumped, with every look answered: still taken as just now)
    service = m.Service()
    service.raised = True
    check(look(), "a raised tunnel's first handshake is new whatever the clock says")
    m.link_present, m.run = real_present, real_run

# --- the handshake's time on the card: seldom, and once more at the end ---
real = {n: getattr(m, n) for n in ("link_present", "run", "keep_handshake", "take_down",
                                   "something_to_undo", "CACHE")}
written = []
wg = {"when": int(time.time())}
m.link_present = lambda: True
m.run = lambda args, data=None: (0, "key\t%d\n" % wg["when"])
m.keep_handshake = lambda k, when: written.append(when)
check(m.RECORD_EVERY == 300, "every five minutes")
service = m.Service()
service.config, service.raised = parse(GOOD), True


def handshake(later):
    wg["when"] += later
    service.handshake_read = None
    service.watch_handshake()


handshake(0)
first = wg["when"]
check(written == [first], "the first at once")
for _ in range(2):
    handshake(120)
    service.recorded -= 120
check(written == [first] and service.unkept[1] == first + 240, "not every handshake")
service.recorded -= 120
handshake(120)
check(written == [first, first + 360] and service.unkept is None, "after five minutes")
handshake(120)
service.keep()
service.keep()
check(written == [first, first + 360, first + 480], "at a stop, once")
# a failed write is tried again at the stop
m.keep_handshake = lambda k, when: (_ for _ in ()).throw(OSError(28, "full"))
handshake(120)
service.keep()
check(service.unkept is not None, "still to be written")
m.keep_handshake = lambda k, when: written.append(when)
service.keep()
check(written[-1] == first + 600 and service.unkept is None, "and then written")
# switched off: written before the tunnel is taken down
with tempfile.TemporaryDirectory() as d:
    order = []
    m.CACHE = d
    m.keep_handshake = lambda k, when: order.append("kept")
    m.take_down = lambda: order.append("down")
    m.something_to_undo = lambda: True
    real_config, m.CONFIG = m.CONFIG, os.path.join(d, "none.conf")
    real_status, m.record_status = m.record_status, lambda **values: None
    handshake(120)
    check(service.step() is False and order == ["kept", "down"], order)
    m.CONFIG, m.record_status = real_config, real_status

for name, value in real.items():
    setattr(m, name, value)

# --- after a suspend: not connected until a new handshake, which is asked for ---
real = {n: getattr(m, n) for n in ("link_present", "run", "keep_handshake", "slept",
                                   "since_boot", "resolve_endpoint")}
ran, clocks = [], {"asleep": 100.0, "boot": 5000.0}
wg = {"when": int(time.time())}
m.slept = lambda: clocks["asleep"]
m.since_boot = lambda: clocks["boot"]
m.link_present = lambda: True
m.keep_handshake = lambda k, when: ran.append(("kept", when))
m.run = lambda args, data=None: ran.append(tuple(args)) or (0, "key\t%d\n" % wg["when"])
service = m.Service()
service.config, service.raised = parse(GOOD), True
service.address, service.network = "203.0.113.1", m.Network(gateways=[("192.0.2.1", "eth0")])
service.looked_up = service.checked = time.monotonic()
check(service.watch_handshake(), "connected")
ran.clear()
service.see_a_wake()
check(not ran and service.fresh(), "no sleep, nothing done")
clocks["asleep"] += 0.2
service.see_a_wake()
check(not ran and service.fresh(), "nor for the clocks' jitter")
service.trying_since -= 1000
service.ntp_due += 3600
clocks["asleep"] += 3600
clocks["boot"] += 3600
service.see_a_wake()
check([a[-2:] for a in ran] == [("persistent-keepalive", "0"),
                                ("persistent-keepalive", str(service.config.keepalive))],
      "a handshake asked for: %s" % ran)
check(all(a[:3] == ("wg", "set", m.IFACE) for a in ran), ran)
check(not service.fresh() and service.looked_up is None and service.checked is None
      and time.monotonic() - service.trying_since < 1
      and service.ntp_due <= time.monotonic(), "everything looked at anew")
ran.clear()
service.see_a_wake()
check(not ran, "once for a sleep")
# the old handshake doesn't pass for a new one
service.handshake_read = None
check(not service.watch_handshake(), "not connected on the old handshake")
# the lookup is tried again soon, until it works
answers = [None, "203.0.113.2"]
m.resolve_endpoint = lambda host, network, query=None: answers.pop(0)
service.connect()
check(service.lookup_failed and service.lookup_soon, "no network yet")
service.looked_up -= m.LOOKUP_RETRY
service.connect()
check(service.address == "203.0.113.2" and not service.lookup_soon, "found")
# the new handshake: connected, and written, as more than RECORD_EVERY has passed
ran.clear()
wg["when"] += 3600
service.handshake_read = None
check(service.watch_handshake(), "connected again")
check(("kept", wg["when"]) in ran, "written after a long sleep: %s" % ran)
for name, value in real.items():
    setattr(m, name, value)

# --- the tunnel's addresses are single hosts ---
done = []
m.ip = lambda v, *args: (done.append(args) or (0, ""))
m.run = lambda args, data=None: (0, "")
m.link_present, m.write_sysctl = lambda: False, lambda path, value: True
c = parse(GOOD.replace("10.0.0.2/32", "192.0.2.200/24, fd00::2/64"))
check(m.raise_tunnel(c, "203.0.113.1"), done)
check([a[2] for a in done if a[:2] == ("addr", "add")]
      == ["192.0.2.200/32", "fd00::2/128"], done)
check(c.dns_servers() == ["10.0.0.1"] and m.server_key(c)
      == m.server_key(parse(GOOD.replace("10.0.0.2/32", "192.0.2.200/24"))), "kept as written")
m.ip = real_ip

# --- the lookup's answers are marked, and only they ---
text = m.ruleset(m.Network())
rule = [line for line in text.splitlines() if "meta mark set" in line]
check(len(rule) == 1 and " ".join(rule[0].split()) ==
      'iifname != "tern-wg0" meta nfproto ipv4 ct state established udp sport 53 '
      "udp dport 61820-61835 meta mark set 0xca6c", rule)
check("hook prerouting priority mangle" in text, "before the route is looked up")

# --- a big step of the clock needs two servers ---
check(m.agreed_offset([]) is None, "no answer")
check(m.agreed_offset([2.0]) == 2.0 and m.agreed_offset([-60.0]) == -60.0, "small: one")
check(m.agreed_offset([3600.0]) is None, "big: not one")
check(m.agreed_offset([3600.0, 3602.0]) == 3601.0, "two agree")
check(m.agreed_offset([3600.0, 0.5]) is None, "one far off")
check(m.agreed_offset([3600.0, 0.5, 0.0]) == 0.25, "the other two")
check(m.agreed_offset([0.5, 3600.0]) == 0.5, "a small first one is taken")

print("all %d checks passed" % ok)
