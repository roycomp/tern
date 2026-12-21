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

refused(b"x" * (16 * 1024 + 1), "too-big", "big")
parse(GOOD + "#" * (16 * 1024 - len(GOOD)))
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
    code, _, err = verb("import", "-", stdin=b"x" * 20000)
    check(code == 3 and "too-big" in err, err)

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
defaults, routed = m.parse_routes(routes)
check(defaults == [("192.0.2.1", "eth0")], defaults)
check([str(n) for n in routed] == ["8.8.8.8/32", "172.20.0.0/16"], routed)

network = m.Network(m.parse_addresses(addresses), defaults, routed)
c = parse(GOOD)
rules = m.desired_rules(4, network)
check((90, "fwmark 0xca6c lookup main") in rules, rules)
check((94, "lookup main suppress_prefixlength 0") in rules and (95, "lookup 200") in rules, rules)
for to in ("8.8.8.8", "172.20.0.0/16"):
    check((93, "to %s lookup 200" % to) in rules, to)
check((91, "to 224.0.0.0/4 lookup main") in rules, "multicast")
six = m.desired_rules(6, network)
check({p for p, _ in six} == {90, 94, 95}, six)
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
check(attributes == {1: bytes([10, 0, 0, 1]), 6: struct.pack("=I", 92), 22: b"\x11",
                     24: struct.pack("=HH", 53, 53)}, attributes)

text = m.ruleset(network)
check("192.0.2.0/24" in text and "100.64.0.0/10" in text, "the box's own subnets")
check(text.index("th dport { 53, 853 } reject") < text.index("ip daddr {"), "no dns to the LAN")
check(text.index("meta mark 0xca6c accept") < text.index("th dport { 53"), "but ours")
huge = m.ruleset(m.Network([ipaddress.ip_network("0.0.0.0/1")]))
check("0.0.0.0/1" not in huge, "a subnet of half of everything is not local")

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
m.add_port_rule = lambda address, protocol: True
for version in (4, 6):
    for refuse in (True, False):
        for had_tunnel in (True, False):
            done = []

            def fake_ip(v, *args):
                done.append(args)
                return (2 if refuse and "suppress_prefixlength" in args else 0), ""

            m.ip = fake_ip
            m.current_rules = lambda v: [(95, "lookup 200")] if had_tunnel else []
            good = m.apply_rules(version, m.Network(), None)
            added = [a[3] for a in done if a[:2] == ("rule", "add")]
            gone = [a[3] for a in done if a[:2] == ("rule", "del")]
            case = (version, refuse, had_tunnel, done)
            check(good != refuse, case)
            if refuse:
                check("95" not in added and ("95" in gone) == had_tunnel, case)
            else:
                check(("95" in added) != had_tunnel and "95" not in gone, case)
                check(added.index("94") < (added.index("95") if "95" in added else 99), case)
m.ip, m.current_rules, m.add_port_rule = real_ip, real_current, real_port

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
