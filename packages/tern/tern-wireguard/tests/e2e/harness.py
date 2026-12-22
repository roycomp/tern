# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""What e2e.py's groups share: the box and what is around it, in network namespaces. Only
inside run.sh's container: it rewrites /etc/resolv.conf and the like.

    box     10.7.0.2, fd00:7::2 on eth0: where tern-wireguard runs, rp_filter as on the box
    router  10.7.0.1: the LAN's other host, gateway and name server; watches every packet
            the box sends
    inet    203.0.113.20: the WireGuard server; behind it "the internet" (198.51.100.7,
            2001:db8:100::7), a public name server 198.51.100.53, the tunnel's name server
            10.200.0.1 and two NTP servers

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
CACHE = "/storage/.cache/tern-wireguard"
RUN = "/run/tern-wireguard"
NOTE = "/run/e2e/systemctl"
LOG = "/run/e2e/service.log"
WEB, WEB6 = "198.51.100.7", "2001:db8:100::7"
ENDPOINT = "203.0.113.20"
NAMED = ENDPOINT + ":51820"
ok = 0

ZONES = {
    "10.7.0.1": {"vpn.example.test": ENDPOINT, "web.example.test": "198.51.100.66"},
    "198.51.100.53": {"vpn.example.test": ENDPOINT},
    "10.200.0.1": {"web.example.test": WEB, "0.pool.ntp.org": "198.51.100.123",
                   "1.pool.ntp.org": "198.51.100.124"},
    "10.7.0.53": {"web.example.test": "198.51.100.77"},     # behind the tunnel
}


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


def read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return ""


def debug():
    for command in ("ip rule; ip -6 rule", "ip route show table all", "nft list ruleset",
                    "cat /run/tern-wireguard/status", "cat /etc/resolv.conf",
                    "wg show all latest-handshakes"):
        print("## " + command)
        print(sh(command, "box", fail=False))
    print("## service log")
    print(read(LOG)[-4000:])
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
            log = open(LOG, "a")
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
    return [json.loads(line) for line in read("/run/e2e/packets").splitlines(True)
            if line.endswith("\n")]


def clear():
    time.sleep(0.3)
    open("/run/e2e/packets", "w").close()


# the box's local network (the last three only where the lan group adds them)
LAN = [ipaddress.ip_network(n) for n in
       ("10.7.0.0/24", "fd00:7::/64", "fe80::/10", "ff00::/8", "224.0.0.0/4",
        "192.0.2.0/24", "2001:db8:7::/64", "2001:db8:77::/64")]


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
import json, socket, struct, sys, threading, time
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

def zone(address):
    with open("/run/e2e/zones.json") as f:
        return json.load(f).get(address)

def dns(address):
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
        table = zone(address)
        if table is None:                        # a silent server
            continue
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
        log.write("ntp %s %s\n" % (peer[0], address))
        now = time.time() + 100 + 2208988800
        stamp = struct.pack("!II", int(now), int(now % 1 * 2 ** 32))
        s.sendto(b"\x24\x02" + bytes(22) + q[40:48] + stamp + stamp, peer)

jobs = []
if role == "router":
    # whatever address a group gives it on the LAN
    jobs = [(tcp, "0.0.0.0", 80), (tcp, "::", 80), (dns, "10.7.0.1")]
else:
    for a in ("198.51.100.7", "2001:db8:100::7"):
        jobs += [(tcp, a, 80), (udp_echo, a, 7)]
    jobs += [(dns, "10.200.0.1"), (dns, "10.7.0.53"), (dns, "198.51.100.53"),
             (ntp, "198.51.100.123"), (ntp, "198.51.100.124")]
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


def lookup(name="web.example.test"):
    """The box's own resolver, so /etc/resolv.conf: the address, or None."""
    out = sh("python3 -I -c \"import socket;print(socket.getaddrinfo('%s',80,"
             "socket.AF_INET)[0][4][0])\"" % name, "box", fail=False).strip()
    return out or None


# --- the tool ------------------------------------------------------------------------

def run_tool(*args, data=None):
    return subprocess.run(in_ns("box") + [TOOL] + list(args), input=data,
                          capture_output=True, timeout=30)


def tool(*args, data=None, expect=0):
    done = run_tool(*args, data=data)
    check(done.returncode == expect, "%s: exit %d %s" % (args, done.returncode,
                                                         done.stderr.decode()))
    return done.stdout.decode() + done.stderr.decode()


def status():
    done = run_tool("status")           # asked in every wait: not a check of its own
    if done.returncode:
        check(False, "status: " + done.stderr.decode())
    return dict(line.split("=", 1) for line in done.stdout.decode().splitlines())


def wait(what, seconds, cond):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if cond():
            check(True, what)
            return
        time.sleep(0.5)
    check(False, "%s (waited %d s): %s" % (what, seconds, status()))


def connected(seconds=25, source="10.200.0.2"):
    # by the status and by the traffic: a status a killed service left is not enough
    wait("connected", seconds, lambda: status().get("state") == "connected"
         and reaches(WEB) == source)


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
        "resolv text": read("/etc/resolv.conf"),
        "sysctl": sh("cat /proc/sys/net/ipv4/conf/all/src_valid_mark", "box"),
    }


def restored(before, what):
    time.sleep(1)
    after = snapshot()
    for k in before:
        check(before[k] == after[k], "%s restored %s:\n%s\n%s"
              % (k, what, before[k], after[k]))


def network_up():
    """What ConnMan gives the box: an address, the default routes, host routes."""
    sh("%s link set eth0 up && %s addr replace 10.7.0.2/24 dev eth0 && "
       "%s addr replace fd00:7::2/64 dev eth0 nodad && "
       "%s route replace default via 10.7.0.1 && "
       "%s -6 route replace default via fd00:7::1" % ((IP,) * 5), "box")


def processes_over(seconds, service):
    """(processes and threads started in the container, CPU seconds of the service and its
    children) over a quiet time. The last PID of this PID namespace is in loadavg."""
    def cpu():
        fields = read("/proc/%d/stat" % service).rsplit(")", 1)[1].split()
        return sum(map(int, fields[11:15])) / os.sysconf("SC_CLK_TCK")
    start, used = int(read("/proc/loadavg").split()[4]), cpu()
    time.sleep(seconds)
    return int(read("/proc/loadavg").split()[4]) - start, cpu() - used


def install():
    lib = "/usr/lib/tern-wireguard"
    os.makedirs(lib, exist_ok=True)
    shutil.copyfile("/pkg/scripts/tern-wireguard", lib + "/tern_wireguard.py")
    sh("python3 -I -m compileall -q -b %s && rm %s/tern_wireguard.py" % (lib, lib))
    shutil.copyfile("/pkg/scripts/tern-wireguard-launcher", TOOL)
    os.chmod(TOOL, 0o755)


def refuse_outside_container():
    if os.environ.get("container") is None and not os.path.exists("/run/.containerenv"):
        raise SystemExit("e2e.py: only inside run.sh's container")
    if read("/proc/self/uid_map").split()[1] == "0":
        raise SystemExit("e2e.py: only rootless: a real root could set the clock")


class Box:
    """The namespaces, the servers, a config's keys and the service's supervisor."""

    def __init__(self, nameserver="10.7.0.1"):
        refuse_outside_container()
        for d in ("/run/e2e", "/run/connman", "/run/libreelec", "/storage/.config",
                  "/storage/.cache", RUN):
            os.makedirs(d, exist_ok=True)
        install()
        self.put("/run/e2e/probe.py", PROBE)
        self.put("/run/e2e/sniffer.py", SNIFFER)
        self.put("/run/e2e/servers.py", SERVERS)
        self.zones = json.loads(json.dumps(ZONES))
        self.write_zones()
        self.put("/usr/bin/systemctl", "#!/bin/sh\necho \"$*\" >>%s\n" % NOTE)
        os.chmod("/usr/bin/systemctl", 0o755)
        self.put("/run/connman/resolv.conf", "nameserver %s\n" % nameserver)
        os.symlink("/run/connman/resolv.conf", "/run/libreelec/resolv.conf")
        subprocess.run(["umount", "/etc/resolv.conf"], capture_output=True)
        if os.path.lexists("/etc/resolv.conf"):
            os.unlink("/etc/resolv.conf")
        os.symlink("/run/libreelec/resolv.conf", "/etc/resolv.conf")

        for ns in ("box", "router", "inet"):
            sh("%s netns add %s" % (IP, ns))
            sh("%s link set lo up" % IP, ns)
        # the path back checked as the image has it (systemd's 50-default.conf)
        sh("echo 0 >/proc/sys/net/ipv4/conf/all/rp_filter;"
           "echo 2 >/proc/sys/net/ipv4/conf/default/rp_filter", "box")
        sh("%s link add eth0 netns box type veth peer name lan0 netns router" % IP)
        sh("echo 2 >/proc/sys/net/ipv4/conf/eth0/rp_filter", "box")
        sh("%s link add wan0 netns router type veth peer name eth0 netns inet" % IP)
        sh("echo 1 >/proc/sys/net/ipv4/ip_forward;"
           " echo 1 >/proc/sys/net/ipv6/conf/all/forwarding;"
           # the router answers for any address asked on the LAN: what a socket bound to
           # eth0 and taken to be "on the link" would get out through
           " echo 1 >/proc/sys/net/ipv4/conf/lan0/proxy_arp", "router")
        sh("%s link set lan0 up; %s addr add 10.7.0.1/24 dev lan0;"
           "%s addr add fd00:7::1/64 dev lan0 nodad; %s link set wan0 up;"
           "%s addr add 203.0.113.1/24 dev wan0;"
           "%s addr add 2001:db8:113::1/64 dev wan0 nodad;"
           "%s route add 198.51.100.0/24 via 203.0.113.20;"
           "%s route add 2001:db8:100::/64 via 2001:db8:113::20" % ((IP,) * 8), "router")
        # a host on the LAN whose address is also a name server's behind the tunnel
        sh("%s addr add 10.7.0.53/24 dev lan0" % IP, "router")
        sh("%s link set eth0 up; %s addr add 203.0.113.20/24 dev eth0;"
           "%s addr add 2001:db8:113::20/64 dev eth0 nodad;"
           "%s route add default via 203.0.113.1;"
           "%s -6 route add default via 2001:db8:113::1;"
           "%s addr add 198.51.100.7/32 dev lo; %s addr add 198.51.100.53/32 dev lo;"
           "%s addr add 198.51.100.123/32 dev lo; %s addr add 198.51.100.124/32 dev lo;"
           "%s addr add 2001:db8:100::7/128 dev lo nodad;"
           "%s addr add 10.7.0.53/32 dev lo" % ((IP,) * 11), "inet")

        self.server_key = sh("wg genkey").strip()
        self.client_key = sh("wg genkey").strip()
        self.server_pub = sh("wg pubkey", data=self.server_key.encode()).strip()
        self.client_pub = sh("wg pubkey", data=self.client_key.encode()).strip()
        self.server_up()

        mac = sh("%s -o link show eth0" % IP, "box").split("link/ether ")[1].split()[0]
        self.background = [subprocess.Popen(
            in_ns("router") + ["python3", "-I", "/run/e2e/sniffer.py",
                               mac.replace(":", "")])]
        for role in ("router", "inet"):
            self.background.append(subprocess.Popen(
                in_ns(role) + ["python3", "-I", "/run/e2e/servers.py", role]))
        # an inbound service on the box (SSH's stand-in)
        self.background.append(subprocess.Popen(
            in_ns("box") + ["python3", "-I", "-c",
             "import socket\ns=socket.create_server(('::',22),family=socket.AF_INET6,"
             "dualstack_ipv6=True)\n"
             "while True:\n c,_=s.accept(); c.sendall(b'ssh'); c.close()"]))
        open(LOG, "w").close()
        network_up()
        time.sleep(2)
        self.supervisor = Supervisor()
        self.supervisor.start()

    @staticmethod
    def put(path, text):
        with open(path, "w") as f:
            f.write(text)

    def write_zones(self):
        self.put("/run/e2e/zones.new", json.dumps(self.zones))
        os.replace("/run/e2e/zones.new", "/run/e2e/zones.json")

    def config(self, allowed="0.0.0.0/0, ::/0",
               address="10.200.0.2/32, fd00:200::2/128",
               endpoint="vpn.example.test:51820", dns="10.200.0.1"):
        return ("[Interface]\nPrivateKey = %s\nAddress = %s\nDNS = %s\n"
                "PostUp = touch /run/e2e/postup\n\n[Peer]\nPublicKey = %s\n"
                "AllowedIPs = %s\nEndpoint = %s\n"
                % (self.client_key, address, dns, self.server_pub, allowed,
                   endpoint)).encode()

    def server_up(self, allowed="10.200.0.2/32,fd00:200::2/128"):
        sh("%s link add wg0 type wireguard" % IP, "inet")
        sh("wg set wg0 listen-port 51820 private-key /dev/stdin", "inet",
           data=self.server_key.encode())
        sh("wg set wg0 peer %s allowed-ips %s" % (self.client_pub, allowed), "inet")
        sh("%s addr add 10.200.0.1/24 dev wg0; %s addr add fd00:200::1/64 dev wg0 nodad;"
           "%s link set wg0 up" % ((IP,) * 3), "inet")

    def server_down(self):
        sh("%s link del wg0" % IP, "inet")

    def start(self, data=None, **kw):
        """Imports a config and waits for the tunnel."""
        tool("import", "-", data=data or self.config(**kw))
        connected(40)

    def stop_for_good(self):
        """The service stopped and not restarted."""
        self.supervisor.enabled = False
        self.supervisor.stop_service()

    def go_on(self):
        self.supervisor.enabled = True
        self.supervisor.start_service()

    def reboot(self):
        """The kernel's state as after a boot, /storage as it was; no service yet."""
        self.stop_for_good()
        sh("%s link del tern-wg0; %s link set eth0 down; %s addr flush dev eth0;"
           "nft flush ruleset; for f in '' -6; do for p in 88 89 90 91 92 93 94 95; do"
           " while %s $f rule del pref $p 2>/dev/null; do :; done; done;"
           " %s $f route flush table 200 2>/dev/null; done; true" % ((IP,) * 5), "box")
        sh("echo 0 >/proc/sys/net/ipv4/conf/all/src_valid_mark", "box")
        shutil.rmtree(RUN)
        os.makedirs(RUN)
        os.unlink("/run/libreelec/resolv.conf")
        os.symlink("/run/connman/resolv.conf", "/run/libreelec/resolv.conf")

    def lan_works(self, what):
        check(reaches("10.7.0.1") == "10.7.0.2", "LAN " + what)
        check(reaches("fd00:7::1") == "fd00:7::2", "LAN v6 " + what)
        check(reaches("10.7.0.2", ns="router", port=22) == "ssh", "SSH from the LAN " + what)

    def closed(self, what):
        """Nothing gets to the internet, nothing is seen on the wire, the LAN works."""
        clear()
        ways = all_ways()
        check(not any(ways.values()), "closed %s: %s" % (what, ways))
        check(not leaks(), "leaks %s: %s" % (what, leaks()[:8]))
        self.lan_works(what)

    def new_log(self):
        """Checks what was logged so far, then starts the log anew."""
        text = read(LOG)
        check(self.client_key not in text and self.server_pub not in text
              and "Traceback" not in text, "no keys and no traceback in the log")
        open(LOG, "w").close()

    def finish(self):
        self.new_log()
        self.stop_for_good()
        for p in self.background:
            p.kill()
        print("all %d checks passed" % ok, flush=True)
