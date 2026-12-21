#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""tern-wireguard, the real program, between network namespaces. Run it with run.sh only:
it rewrites /etc/resolv.conf and the like, which is meant for a throwaway container.

    box     10.7.0.2, fd00:7::2 on eth0: where tern-wireguard runs
    router  10.7.0.1: the LAN's other host, gateway and name server; watches every packet
            the box sends
    inet    203.0.113.20: the WireGuard server; behind it "the internet" (198.51.100.7,
            2001:db8:100::7), the tunnel's name server 10.200.0.1 and an NTP server

systemd is stood in for: a systemctl that leaves a note, and a supervisor here that starts,
restarts (also after a crash) and, as the path unit, starts the service for a copied file.
"""
import ipaddress
import json
import os
import shutil
import subprocess
import threading
import time

IP = "/opt/harness/ip"
TOOL = "/usr/bin/tern-wireguard"         # installed below, as package.mk does
CONFIG = "/storage/.config/tern-wireguard.conf"
RUN = "/run/tern-wireguard"
NOTE = "/run/e2e/systemctl"
ok = 0
WEB, WEB6 = "198.51.100.7", "2001:db8:100::7"
ENDPOINT = "203.0.113.20"


def in_ns(ns):
    # not "ip netns exec": it mounts /sys, which a rootless container may not
    return ["nsenter", "--net=/run/netns/" + ns]


def check(cond, what):
    global ok
    if not cond:
        print("FAIL: " + what, flush=True)
        debug()
        raise SystemExit(1)
    ok += 1


def section(text):
    print("--- " + text, flush=True)


def sh(command, ns=None, data=None, fail=True):
    args = ["sh", "-c", command]
    if ns:
        args = in_ns(ns) + args
    done = subprocess.run(args, input=data, capture_output=True, timeout=60)
    if fail and done.returncode:
        raise SystemExit("%s: %s: %s" % (ns, command, done.stderr.decode()))
    return done.stdout.decode()


def debug():
    for command in ("ip rule; ip -6 rule", "ip route show table all", "nft list ruleset",
                    "cat /run/tern-wireguard/status", "cat /etc/resolv.conf",
                    "wg show all latest-handshakes"):
        print("## " + command)
        print(sh(command, "box", fail=False))
    print("## service log")
    print(open("/run/e2e/service.log").read()[-4000:])
    print("## leaks since the last clear")
    print("\n".join(map(str, sniffed()[-40:])))


# --- the service's supervisor --------------------------------------------------------

class Supervisor(threading.Thread):
    def __init__(self):
        super().__init__(daemon=True)
        self.process = None
        self.lock = threading.RLock()
        self.restart_at = None
        self.seen = self.stat()
        self.enabled = True

    def stat(self):
        try:
            s = os.stat(CONFIG)
            return (s.st_mtime_ns, s.st_size, s.st_ino)
        except OSError:
            return None

    def start_service(self):
        with self.lock:
            log = open("/run/e2e/service.log", "a")
            self.process = subprocess.Popen(
                in_ns("box") + [TOOL, "run"], stdout=log, stderr=log)
            self.restart_at = None

    def stop_service(self):
        with self.lock:
            if self.process and self.process.poll() is None:
                self.process.terminate()
                self.process.wait(10)
            self.process = None
            self.restart_at = None

    def running(self):
        return self.process is not None and self.process.poll() is None

    def run(self):
        while True:
            time.sleep(0.1)
            with self.lock:
                if os.path.exists(NOTE):
                    os.unlink(NOTE)
                    self.stop_service()
                    self.start_service()
                if not self.enabled:
                    continue
                if self.process and self.process.poll() not in (None, 0):
                    if self.restart_at is None:
                        self.restart_at = time.monotonic() + 2
                    elif time.monotonic() >= self.restart_at:
                        self.start_service()
                now = self.stat()
                if now != self.seen:            # the path unit
                    self.seen = now
                    if not self.running():
                        self.start_service()


# --- what the box sends --------------------------------------------------------------

SNIFFER = r"""
import socket, struct, sys, json, ipaddress
mac = bytes.fromhex(sys.argv[1])
s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
s.bind(("lan0", 0))
out = open("/run/e2e/packets", "a", buffering=1)
while True:
    f = s.recv(65535)
    if f[6:12] != mac:
        continue
    kind = struct.unpack("!H", f[12:14])[0]
    p = f[14:]
    rec = {"kind": "other-%04x" % kind}
    if kind == 0x0806:
        rec = {"kind": "arp"}
    elif kind in (0x0800, 0x86dd):
        if kind == 0x0800:
            ihl, proto = (p[0] & 15) * 4, p[9]
            src, dst, body = p[12:16], p[16:20], p[ihl:]
        else:
            proto, src, dst, body = p[6], p[8:24], p[24:40], p[40:]
            while proto in (0, 43, 60):
                proto, body = body[0], body[(body[1] + 1) * 8:]
        rec = {"kind": "ip", "proto": proto, "dst": str(ipaddress.ip_address(dst))}
        if proto in (6, 17):
            rec["sport"], rec["dport"] = struct.unpack("!HH", body[:4])
            if proto == 17 and rec["dport"] == 53:
                q, at, labels = body[8:], 12, []
                while at < len(q) and q[at]:
                    labels.append(q[at + 1:at + 1 + q[at]].decode("latin1"))
                    at += 1 + q[at]
                rec["name"] = ".".join(labels)
        elif proto in (1, 58):
            rec["type"] = body[0]
    out.write(json.dumps(rec) + "\n")
"""


def sniffed():
    try:
        with open("/run/e2e/packets") as f:
            return [json.loads(line) for line in f if line.endswith("\n")]
    except OSError:
        return []


def clear():
    time.sleep(0.3)
    open("/run/e2e/packets", "w").close()


LAN = [ipaddress.ip_network(n) for n in
       ("10.7.0.0/24", "fd00:7::/64", "fe80::/10", "ff00::/8", "224.0.0.0/4")]


def leaks():
    """What left the box outside the tunnel and should not have."""
    time.sleep(0.5)
    bad = []
    for p in sniffed():
        if p["kind"] == "arp":
            continue
        if p["kind"] != "ip":
            bad.append(p)
            continue
        dst = ipaddress.ip_address(p["dst"])
        if p["proto"] == 17 and p["dst"] == ENDPOINT and p.get("dport") == 51820:
            continue                                       # WireGuard's own
        if p["proto"] == 17 and p.get("dport") == 53 and p.get("name") == "vpn.example.test":
            continue                                       # the endpoint's lookup
        if p.get("dport") in (53, 853):
            bad.append(p)
        elif not any(dst.version == n.version and dst in n for n in LAN):
            bad.append(p)
    return bad


def lookups():
    time.sleep(0.3)
    return sum(1 for p in sniffed() if p.get("name") == "vpn.example.test")


def wireguard_seen():
    time.sleep(0.3)
    return sum(1 for p in sniffed() if p.get("dport") == 51820)


# --- servers -------------------------------------------------------------------------

SERVERS = r"""
import socket, struct, sys, threading, time, ipaddress, json
role = sys.argv[1]
log = open("/run/e2e/%s.log" % role, "a", buffering=1)

def tcp(address, port):
    fam = socket.AF_INET6 if ":" in address else socket.AF_INET
    s = socket.socket(fam, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if fam == socket.AF_INET6:
        s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    s.bind((address, port))
    s.listen(50)
    while True:
        c, peer = s.accept()
        try:
            c.sendall(peer[0].encode())
        except OSError:
            pass
        c.close()

def udp_echo(address, port):
    fam = socket.AF_INET6 if ":" in address else socket.AF_INET
    s = socket.socket(fam, socket.SOCK_DGRAM)
    s.bind((address, port))
    while True:
        data, peer = s.recvfrom(2048)
        s.sendto(peer[0].encode(), peer)

def dns(address, table):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((address, 53))
    while True:
        q, peer = s.recvfrom(2048)
        at, labels = 12, []
        while q[at]:
            labels.append(q[at + 1:at + 1 + q[at]].decode("latin1"))
            at += 1 + q[at]
        name, qtype = ".".join(labels).lower(), struct.unpack("!H", q[at + 1:at + 3])[0]
        log.write("dns %s %s %d\n" % (peer[0], name, qtype))
        question = q[12:at + 5]
        found = table.get(name)
        flags = 0x8180 if found else 0x8183
        answer = b""
        if found and qtype == 1:
            answer = b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 1, 4) + socket.inet_aton(found)
        s.sendto(q[:2] + struct.pack("!HHHHH", flags, 1, 1 if answer else 0, 0, 0)
                 + question + answer, peer)

def ntp(address):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((address, 123))
    while True:
        q, peer = s.recvfrom(512)
        log.write("ntp %s\n" % peer[0])
        now = time.time() + 100 + 2208988800
        stamp = struct.pack("!II", int(now), int(now % 1 * 2 ** 32))
        s.sendto(b"\x24\x02" + bytes(22) + q[40:48] + stamp + stamp, peer)

jobs = []
if role == "router":
    jobs = [(tcp, "10.7.0.1", 80), (tcp, "fd00:7::1", 80), (tcp, "10.7.0.53", 80),
            (dns, "10.7.0.1", {"vpn.example.test": "203.0.113.20",
                               "web.example.test": "198.51.100.66"})]
else:
    for a in ("198.51.100.7", "2001:db8:100::7"):
        jobs += [(tcp, a, 80), (udp_echo, a, 7)]
    jobs += [(dns, "10.200.0.1", {"web.example.test": "198.51.100.7",
                                  "0.pool.ntp.org": "198.51.100.123"}),
             (ntp, "198.51.100.123"),
             (dns, "10.7.0.53", {"web.example.test": "198.51.100.77"})]
for job in jobs:
    threading.Thread(target=job[0], args=job[1:], daemon=True).start()
while True:
    time.sleep(60)
"""

PROBE = r"""
import socket, sys
proto, address, port, dev = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4]
fam = socket.AF_INET6 if ":" in address else socket.AF_INET
s = socket.socket(fam, socket.SOCK_STREAM if proto == "tcp" else socket.SOCK_DGRAM)
s.settimeout(2)
try:
    if dev != "-":
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, dev.encode())
    s.connect((address, port))
    if proto == "udp":
        s.send(b"hello")
    print("ok " + s.recv(100).decode())
except OSError as e:
    print("fail %s" % (e.errno or "timeout"))
"""


def probe(proto, address, port=None, dev="-", ns="box"):
    port = port or (80 if proto == "tcp" else 7)
    out = sh("python3 -I /run/e2e/probe.py %s %s %d %s" % (proto, address, port, dev), ns)
    return out.split()


def reaches(address, proto="tcp", **kw):
    r = probe(proto, address, **kw)
    return r[1] if r[0] == "ok" else None


def all_ways():
    """Every kind of socket to the internet: {name: the address the server saw, or None}."""
    out = {}
    for name, address in (("v4", WEB), ("v6", WEB6)):
        for proto in ("tcp", "udp"):
            for dev in ("-", "eth0"):
                out["%s %s %s" % (name, proto, dev)] = reaches(address, proto, dev=dev)
    return out


# --- the tool ------------------------------------------------------------------------

def tool(*args, data=None, expect=0):
    done = subprocess.run(in_ns("box") + [TOOL] + list(args), input=data,
                          capture_output=True, timeout=30)
    check(done.returncode == expect, "%s: exit %d %s" % (args, done.returncode,
                                                         done.stderr.decode()))
    return done.stdout.decode() + done.stderr.decode()


def status():
    return dict(line.split("=", 1) for line in tool("status").splitlines())


def wait(what, seconds, cond):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if cond():
            check(True, what)
            return
        time.sleep(0.5)
    check(False, "%s (waited %d s): %s" % (what, seconds, status()))


def connected(seconds=25):
    # by the status and by the traffic: a status a killed service left is not enough
    wait("connected", seconds, lambda: status().get("state") == "connected"
         and reaches(WEB) == "10.200.0.2")


def snapshot():
    return {
        "rules": sh("ip rule; ip -6 rule", "box"),
        "routes": sh("%s route show table all | grep -v '^local\\|^broadcast\\|^multicast'"
                     " | sed 's/ expires.*//;s/ linkdown//' | sort;"
                     "%s -6 route show table all | grep -v '^local\\|^multicast' | sort"
                     % (IP, IP), "box"),
        "links": sh("%s -o link show | cut -d: -f2" % IP, "box"),
        "nft": sh("nft list ruleset", "box"),
        "resolv": os.readlink("/run/libreelec/resolv.conf"),
        "resolv text": open("/etc/resolv.conf").read(),
        "sysctl": sh("cat /proc/sys/net/ipv4/conf/all/src_valid_mark", "box"),
    }


def network_up():
    """What ConnMan gives the box: an address, the default routes, host routes."""
    sh("%s link set eth0 up && %s addr replace 10.7.0.2/24 dev eth0 && "
       "%s addr replace fd00:7::2/64 dev eth0 nodad && "
       "%s route replace default via 10.7.0.1 && "
       "%s -6 route replace default via fd00:7::1" % ((IP,) * 5), "box")


def install():
    lib = "/usr/lib/tern-wireguard"
    os.makedirs(lib, exist_ok=True)
    shutil.copyfile("/pkg/scripts/tern-wireguard", lib + "/tern_wireguard.py")
    sh("python3 -I -m compileall -q -b %s && rm %s/tern_wireguard.py" % (lib, lib))
    shutil.copyfile("/pkg/scripts/tern-wireguard-launcher", TOOL)
    os.chmod(TOOL, 0o755)


def main():
    if os.environ.get("container") is None and not os.path.exists("/run/.containerenv"):
        raise SystemExit("e2e.py: only inside run.sh's container")
    with open("/proc/self/uid_map") as f:
        if f.read().split()[1] == "0":
            raise SystemExit("e2e.py: only rootless: a real root could set the clock")

    for d in ("/run/e2e", "/run/connman", "/run/libreelec", "/storage/.config",
              "/storage/.cache", RUN):
        os.makedirs(d, exist_ok=True)
    install()
    with open("/run/e2e/probe.py", "w") as f:
        f.write(PROBE)
    with open("/usr/bin/systemctl", "w") as f:
        f.write("#!/bin/sh\necho \"$*\" >>%s\n" % NOTE)
    os.chmod("/usr/bin/systemctl", 0o755)
    with open("/run/connman/resolv.conf", "w") as f:
        f.write("nameserver 10.7.0.1\n")
    os.symlink("/run/connman/resolv.conf", "/run/libreelec/resolv.conf")
    subprocess.run(["umount", "/etc/resolv.conf"], capture_output=True)
    if os.path.lexists("/etc/resolv.conf"):
        os.unlink("/etc/resolv.conf")
    os.symlink("/run/libreelec/resolv.conf", "/etc/resolv.conf")

    for ns in ("box", "router", "inet"):
        sh("%s netns add %s" % (IP, ns))
        sh("%s link set lo up" % IP, ns)
    sh("%s link add eth0 netns box type veth peer name lan0 netns router" % IP)
    sh("%s link add wan0 netns router type veth peer name eth0 netns inet" % IP)
    sh("echo 1 >/proc/sys/net/ipv4/ip_forward; echo 1 >/proc/sys/net/ipv6/conf/all/forwarding;"
       # the router answers for any address asked on the LAN: what a socket bound to eth0
       # and taken to be "on the link" would get out through
       " echo 1 >/proc/sys/net/ipv4/conf/lan0/proxy_arp", "router")
    sh("%s link set lan0 up; %s addr add 10.7.0.1/24 dev lan0;"
       "%s addr add fd00:7::1/64 dev lan0 nodad; %s link set wan0 up;"
       "%s addr add 203.0.113.1/24 dev wan0; %s addr add 2001:db8:113::1/64 dev wan0 nodad;"
       "%s route add 198.51.100.0/24 via 203.0.113.20;"
       "%s route add 2001:db8:100::/64 via 2001:db8:113::20" % ((IP,) * 8), "router")
    # a host on the LAN whose address is also a name server's behind the tunnel
    sh("%s addr add 10.7.0.53/24 dev lan0" % IP, "router")
    sh("%s link set eth0 up; %s addr add 203.0.113.20/24 dev eth0;"
       "%s addr add 2001:db8:113::20/64 dev eth0 nodad;"
       "%s route add default via 203.0.113.1; %s -6 route add default via 2001:db8:113::1;"
       "%s addr add 198.51.100.7/32 dev lo; %s addr add 198.51.100.123/32 dev lo;"
       "%s addr add 2001:db8:100::7/128 dev lo nodad;"
       "%s addr add 10.7.0.53/32 dev lo" % ((IP,) * 9), "inet")

    server_key = sh("wg genkey").strip()
    client_key = sh("wg genkey").strip()
    server_pub = sh("wg pubkey", data=server_key.encode()).strip()
    client_pub = sh("wg pubkey", data=client_key.encode()).strip()

    def server_up():
        sh("%s link add wg0 type wireguard" % IP, "inet")
        sh("wg set wg0 listen-port 51820 private-key /dev/stdin", "inet",
           data=server_key.encode())
        sh("wg set wg0 peer %s allowed-ips 10.200.0.2/32,fd00:200::2/128" % client_pub, "inet")
        sh("%s addr add 10.200.0.1/24 dev wg0; %s addr add fd00:200::1/64 dev wg0 nodad;"
           "%s link set wg0 up" % ((IP,) * 3), "inet")

    server_up()
    mac = sh("%s -o link show eth0" % IP, "box").split("link/ether ")[1].split()[0].replace(":", "")
    with open("/run/e2e/sniffer.py", "w") as f:
        f.write(SNIFFER)
    with open("/run/e2e/servers.py", "w") as f:
        f.write(SERVERS)
    background = [subprocess.Popen(in_ns("router") + ["python3", "-I",
                                    "/run/e2e/sniffer.py", mac])]
    for role in ("router", "inet"):
        background.append(subprocess.Popen(
            in_ns(role) + ["python3", "-I", "/run/e2e/servers.py", role]))
    # an inbound service on the box (SSH's stand-in)
    background.append(subprocess.Popen(
        in_ns("box") + ["python3", "-I", "-c",
         "import socket\ns=socket.socket()\ns.bind(('0.0.0.0',22))\ns.listen(9)\n"
         "while True:\n c,_=s.accept(); c.sendall(b'ssh'); c.close()"]))
    open("/run/e2e/service.log", "w").close()
    network_up()
    time.sleep(2)
    supervisor = Supervisor()
    supervisor.start()

    def config(allowed="0.0.0.0/0, ::/0", address="10.200.0.2/32, fd00:200::2/128",
               endpoint="vpn.example.test:51820"):
        return ("[Interface]\nPrivateKey = %s\nAddress = %s\nDNS = 10.200.0.1\n"
                "PostUp = touch /run/e2e/postup\n\n[Peer]\nPublicKey = %s\n"
                "AllowedIPs = %s\nEndpoint = %s\n"
                % (client_key, address, server_pub, allowed, endpoint)).encode()

    def lan_works(what):
        check(reaches("10.7.0.1") == "10.7.0.2", "LAN " + what)
        check(reaches("fd00:7::1") == "fd00:7::2", "LAN v6 " + what)
        check(reaches("10.7.0.2", ns="router", port=22) == "ssh", "SSH from the LAN " + what)

    section("before: no VPN, everything goes straight out")
    before = snapshot()
    check(status() == {"config": "none", "enabled": "no", "state": "off"}, "status none")
    ways = all_ways()
    check(all(v in ("10.7.0.2", "fd00:7::2") for v in ways.values()), "direct: %s" % ways)
    check(leaks(), "the watcher sees direct traffic")
    lan_works("without a config")

    section("import: connects by itself, everything through the tunnel")
    tool("import", "-", data=config())
    connected()
    s = status()
    check(s["enabled"] == "yes" and s["endpoint"] == "vpn.example.test:51820"
          and s["ignored"] == "PostUp" and "handshake" in s and "problem" not in s, str(s))
    check(not os.path.exists("/run/e2e/postup"), "PostUp never run")
    check(os.stat(CONFIG).st_mode & 0o777 == 0o600, "0600")
    clear()
    ways = all_ways()
    for name, seen in ways.items():
        if name.endswith("eth0"):
            check(seen is None, "bound to eth0: %s %s" % (name, seen))
        else:
            want = "10.200.0.2" if name.startswith("v4") else "fd00:200::2"
            check(seen == want, "through the tunnel: %s %s" % (name, seen))
    check(not leaks(), "nothing outside the tunnel: %s" % leaks()[:5])
    check(wireguard_seen() > 0, "WireGuard's packets")
    check("nameserver 10.200.0.1" in open("/etc/resolv.conf").read(), "the config's DNS")
    out = sh("python3 -I -c \"import socket;print(socket.getaddrinfo('web.example.test',80,"
             "socket.AF_INET)[0][4][0])\"", "box").strip()
    check(out == WEB, "names asked through the tunnel: " + out)
    clear()
    check(probe("udp", "10.7.0.1", port=53)[0] == "fail", "no DNS to the router")
    check(probe("udp", "10.7.0.1", port=53, dev="eth0")[0] == "fail",
          "nor from a socket bound to eth0 (ConnMan's)")
    check(not leaks(), "no query on the wire: %s" % leaks()[:5])
    lan_works("with the tunnel up")
    clear()
    sh("python3 -I -c \"import socket;s=socket.socket(2,2);"
       "s.setsockopt(socket.SOL_SOCKET,25,b'eth0');s.sendto(b'x',('224.0.0.251',5353));"
       "t=socket.socket(2,2);t.sendto(b'x',('239.255.255.250',1900))\"", "box")
    time.sleep(0.5)
    check({p["dst"] for p in sniffed() if p.get("proto") == 17} >= {
        "224.0.0.251", "239.255.255.250"}, "multicast (mDNS, SSDP) stays on the LAN")
    check(sh("wg show tern-wg0 fwmark", "box").strip() == "0xca6c", "fwmark")
    check(sh("cat /proc/sys/net/ipv4/conf/all/src_valid_mark", "box").strip() == "1", "sysctl")

    section("nothing new comes in from the tunnel")
    check(probe("tcp", "10.200.0.2", port=22, ns="inet")[0] == "fail", "SSH from the tunnel")
    check(sh("busybox ping -c 1 -W 2 10.200.0.2 >/dev/null && echo yes", "inet",
             fail=False).strip() == "yes", "a ping is answered")

    section("NTP through the tunnel, and the handshake kept")
    wait("asked NTP", 15, lambda: "ntp 10.200.0.2" in open("/run/e2e/inet.log").read())
    wait("handshake kept", 5,
         lambda: os.path.exists("/storage/.cache/tern-wireguard/handshake"))
    wait("tried to set the clock (refused in a container)", 5,
         lambda: "could not set the clock" in open("/run/e2e/service.log").read())

    section("rules and routes hold still (no loop of our own changes)")
    monitor = sh("timeout 6 %s monitor link address route rule || true" % IP, "box")
    check(monitor.strip() == "", "changes while idle: " + monitor[:600])
    rules = sh("ip rule; ip -6 rule", "box")
    check(rules.count("fwmark 0xca6c") == 2 and rules.count("suppress_prefixlength") == 2,
          "one rule each: " + rules)

    section("ConnMan's doings: its resolv.conf, host routes, a route by the router")
    os.symlink("/run/connman/resolv.conf", "/run/libreelec/r.new")
    os.replace("/run/libreelec/r.new", "/run/libreelec/resolv.conf")
    wait("the override is back", 6,
         lambda: "nameserver 10.200.0.1" in open("/etc/resolv.conf").read())
    sh("%s route add %s/32 via 10.7.0.1" % (IP, WEB), "box")
    wait("a host route by the router is taken into the tunnel", 8,
         lambda: reaches(WEB) == "10.200.0.2")
    sh("%s route del %s/32" % (IP, WEB), "box")
    wait("its rule goes with it", 8,
         lambda: "to %s " % WEB not in sh("ip rule", "box"))

    section("the server goes away: closed, and nothing on the wire but WireGuard")
    sh("%s link del wg0" % IP, "inet")
    clear()
    ways = all_ways()
    check(not any(ways.values()), "all fail: %s" % ways)
    check(probe("udp", "10.7.0.1", port=53)[0] == "fail", "no DNS to the router")
    check(probe("udp", "8.8.8.8", port=53, dev="eth0")[0] == "fail", "no DNS out")
    time.sleep(3)
    check(not leaks(), "leaks: %s" % leaks()[:8])
    lan_works("with the server gone")

    section("kill -9 the service: closed, and it comes back")
    supervisor.enabled = False
    supervisor.process.kill()
    time.sleep(1)
    clear()
    ways = all_ways()
    check(not any(ways.values()), "after a crash: %s" % ways)
    check(not leaks(), "leaks: %s" % leaks()[:8])
    lan_works("after a crash")
    server_up()
    supervisor.enabled = True
    connected(40)
    check(reaches(WEB) == "10.200.0.2", "back")

    section("control: without the nftables chain a bound socket would get out")
    supervisor.enabled = False
    supervisor.stop_service()
    sh("nft delete table inet tern_wireguard", "box")
    clear()
    probe("tcp", WEB, dev="eth0")
    check(leaks(), "routing alone is no guarantee (the chain is what holds it)")
    supervisor.enabled = True
    supervisor.start_service()
    connected(40)
    check(reaches(WEB, dev="eth0") is None, "closed again")

    section("the cable out and in")
    sh("%s link set eth0 down" % IP, "box")
    wait("no network seen", 45,
         lambda: status().get("problem") == "no-network" or status()["state"] == "connected")
    clear()
    network_up()
    wait("through again", 40, lambda: reaches(WEB) == "10.200.0.2")
    check(not leaks(), "leaks: %s" % leaks()[:8])

    section("off: everything as before")
    tool("off")
    wait("off", 10, lambda: status()["state"] == "off" and not os.path.exists(RUN + "/active"))
    time.sleep(1)
    after = snapshot()
    for k in before:
        check(before[k] == after[k], "%s restored:\n%s\n%s" % (k, before[k], after[k]))
    check(os.path.exists(CONFIG) and status()["enabled"] == "no", "config kept")
    check(reaches(WEB) == "10.7.0.2" and reaches(WEB, dev="eth0") == "10.7.0.2", "direct again")

    section("on again")
    tool("on")
    connected(40)
    check(reaches(WEB) == "10.200.0.2", "through")

    section("a boot: the guard before the network, then the service")
    supervisor.enabled = False
    supervisor.stop_service()
    sh("%s link del tern-wg0; %s link set eth0 down; %s addr flush dev eth0;"
       "nft flush ruleset; for f in '' -6; do for p in 90 91 92 93 94 95; do"
       " while %s $f rule del pref $p 2>/dev/null; do :; done; done;"
       " %s $f route flush table 200 2>/dev/null; done; true" % ((IP,) * 5), "box")
    sh("echo 0 >/proc/sys/net/ipv4/conf/all/src_valid_mark", "box")    # as after a boot
    shutil.rmtree(RUN)
    os.makedirs(RUN)
    os.unlink("/run/libreelec/resolv.conf")
    os.symlink("/run/connman/resolv.conf", "/run/libreelec/resolv.conf")
    tool("guard")
    check(status()["state"] == "connecting", "status after the guard: %s" % status())
    clear()
    network_up()
    time.sleep(2)
    ways = all_ways()
    check(not any(ways.values()), "closed before the service runs: %s" % ways)
    check(not leaks(), "leaks at boot: %s" % leaks()[:8])
    lan_works("at boot")
    supervisor.enabled = True
    supervisor.start_service()
    connected(40)
    check(reaches(WEB) == "10.200.0.2", "through after boot")

    section("a clock behind the last handshake")
    path = "/storage/.cache/tern-wireguard/handshake"
    with open(path) as f:
        kept = json.load(f)
    with open(path, "w") as f:
        json.dump({k: int(time.time()) + 4000000 for k in kept}, f)
    open("/run/e2e/service.log", "w").close()
    supervisor.stop_service()
    supervisor.start_service()
    wait("moves the clock up", 15,
         lambda: "behind the last handshake" in open("/run/e2e/service.log").read())
    connected(40)

    section("no IPv6 in the config: IPv6 is closed")
    tool("import", "-", data=config("0.0.0.0/0", "10.200.0.2/32"))
    connected(40)
    clear()
    ways = all_ways()
    check(ways["v4 tcp -"] == "10.200.0.2" and ways["v4 udp -"] == "10.200.0.2", str(ways))
    check(not any(v for k, v in ways.items() if k.startswith("v6") or k.endswith("eth0")),
          "v6 closed: %s" % ways)
    check(not leaks(), "leaks: %s" % leaks()[:8])

    section("a broken file copied over: the tunnel stays, the status says so")
    with open(CONFIG, "w") as f:
        f.write("[Interface]\nPrivateKey = half\n")
    wait("says invalid", 10, lambda: status().get("config") == "invalid")
    time.sleep(5)
    s = status()
    check(s["reason"] == "bad-private-key" and s["state"] == "connected"
          and s["endpoint"] == "vpn.example.test:51820", str(s))
    check(reaches(WEB) == "10.200.0.2", "the running tunnel")
    supervisor.stop_service()
    supervisor.start_service()
    time.sleep(5)
    check(status()["state"] == "connected" and reaches(WEB) == "10.200.0.2",
          "and after a restart of the service: %s" % status())

    section("no such endpoint name")
    with open(CONFIG, "w") as f:
        f.write(config(endpoint="nowhere.example.test:51820").decode())
    wait("says lookup", 60, lambda: status().get("problem") == "endpoint-lookup"
         and status()["state"] == "failed")
    check(reaches(WEB) is None and reaches(WEB, dev="eth0") is None, "closed")

    section("a config whose DNS server has a local host's address")
    tool("import", "-", data=config(endpoint=ENDPOINT + ":51820").replace(
        b"DNS = 10.200.0.1", b"DNS = 10.7.0.53"))
    connected(40)
    clear()
    out = sh("python3 -I -c \"import socket;print(socket.getaddrinfo('web.example.test',80,"
             "socket.AF_INET)[0][4][0])\"", "box").strip()
    check(out == "198.51.100.77", "its DNS through the tunnel: " + out)
    check(reaches("10.7.0.53") == "10.7.0.2", "the rest to that address stays on the LAN")
    check(not leaks(), "no query on the wire: %s" % leaks()[:5])
    rules = sh("ip rule", "box")
    check(rules.count("to 10.7.0.53") == 2 and "10.200.0.1" not in rules, rules)

    section("no handshake")
    sh("%s link del wg0" % IP, "inet")
    tool("import", "-", data=config(endpoint=ENDPOINT + ":51820"))
    clear()
    wait("says no handshake", 60, lambda: status().get("problem") == "no-handshake"
         and status()["state"] == "failed")
    check(reaches(WEB) is None and reaches(WEB6) is None, "closed")
    check(not leaks(), "leaks: %s" % leaks()[:8])
    check(lookups() == 0, "an address needs no lookup")
    server_up()
    connected(60)

    section("off, a copied file turns it on again; then remove")
    tool("off")
    wait("off", 10, lambda: not os.path.exists(RUN + "/active"))
    wait("the service ended", 10, lambda: not supervisor.running())
    with open(CONFIG, "w") as f:
        f.write(config(endpoint=ENDPOINT + ":51820").decode())
    time.sleep(3)
    check(status()["enabled"] == "no", "the file that was switched off stays off")
    with open("/tmp/new.conf", "wb") as f:
        f.write(config() + b"# new\n")
    os.chmod("/tmp/new.conf", 0o644)
    shutil.copyfile("/tmp/new.conf", CONFIG)
    os.chmod(CONFIG, 0o644)
    connected(40)
    check(os.stat(CONFIG).st_mode & 0o777 == 0o600, "mode put right")
    tool("remove")
    wait("removed", 10, lambda: not os.path.exists(RUN + "/active"))
    time.sleep(1)
    after = snapshot()
    for k in before:
        check(before[k] == after[k], "%s restored after remove:\n%s\n%s"
              % (k, before[k], after[k]))
    check(not os.path.exists(CONFIG) and status() == {
        "config": "none", "enabled": "no", "state": "off"}, "gone")
    ways = all_ways()
    check(all(v in ("10.7.0.2", "fd00:7::2") for v in ways.values()), "direct: %s" % ways)

    text = open("/run/e2e/service.log").read()
    check(client_key not in text and server_pub not in text and "Traceback" not in text,
          "no keys and no traceback in the log")
    supervisor.enabled = False
    supervisor.stop_service()
    for p in background:
        p.kill()
    print("all %d checks passed" % ok)


if __name__ == "__main__":
    main()
