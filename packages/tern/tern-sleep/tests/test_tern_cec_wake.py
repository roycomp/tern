#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-cec-wake, with the hardware, sysfs and systemd stubbed. Self-contained: not
installed into the image (the package installs only scripts/tern-cec-wake).

    python3 -I -B packages/tern/tern-sleep/tests/test_tern_cec_wake.py [path/to/tern-cec-wake]

Without an argument it tests the tool next to this directory. Prints "all N checks passed".
"""
import atexit
import contextlib
import importlib.machinery
import importlib.util
import io
import json
import os
import shutil
import signal
import sys
import tempfile
here = os.path.dirname(os.path.abspath(__file__))
path = (sys.argv[1] if len(sys.argv) > 1
        else os.path.join(here, "..", "scripts", "tern-cec-wake"))
loader = importlib.machinery.SourceFileLoader("tcw", path)
spec = importlib.util.spec_from_loader("tcw", loader)
m = importlib.util.module_from_spec(spec); loader.exec_module(m)
real = {n: getattr(m, n) for n in ("read_config", "shipped_build")}
ok = 0
def check(cond, what):
    global ok
    if not cond: raise SystemExit("FAIL: " + str(what))
    ok += 1

# ioctl numbers as the kernel computes them: _IOR('a',1,__u16), _IOR('a',3,struct cec_log_addrs)
check(m.CEC_ADAP_G_PHYS_ADDR == 0x80026101, hex(m.CEC_ADAP_G_PHYS_ADDR))
check(m.ctypes.sizeof(m.CecLogAddrs) == 92, "struct size")
check(m.CEC_ADAP_G_LOG_ADDRS == 0x805C6103, hex(m.CEC_ADAP_G_LOG_ADDRS))

# wake values: HDMI0 only, and only with a TV's address and tern-shell's
V = {"WAKE_SOURCES": 0x15, "WAKE_CEC_PA": 0x1000, "WAKE_CEC_LA": 4}
check(m.wake_values({"pa": 0x1000, "la": 4}) == V, "TV on its HDMI 1, tern-shell at 4")
check(m.wake_values({"pa": 0x3000, "la": 8})["WAKE_CEC_PA"] == 0x3000, "other input, other LA")
check(m.wake_values({"pa": 0x1000, "la": None}) is None, "no address claimed yet")
check(m.wake_values({"pa": 0xFFFF, "la": 4}) is None, "no TV")
check(m.wake_values(None) is None, "no HDMI0 adapter")
NEW = m.ROUTING_CHANGE_SINCE                  # the 2026-12-15 bootloader
check(m.wake_values({"pa": 0x1000, "la": 4}, 1796195647) == V, "2026-12-02: no bit 6")
for build in (NEW, NEW + 86400):
    check(m.wake_values({"pa": 0x1000, "la": 4}, build) == dict(V, WAKE_SOURCES=0x55),
          "routing change too from 2026-12-15")
check(m.pa_text(0x1200) == "1.2.0.0" and m.pa_text(0xFFFF) is None, "pa_text")
check(m.day(None) == "unknown" and m.day(1796195647) == "2026-12-02", "day")

# config edits
base = "[all]\nBOOT_UART=1\nPOWER_OFF_ON_HALT=0\nBOOT_ORDER=0xf41\n"
on = m.with_wake(base, V)
check(on == base + "# tern-cec-wake\n[all]\nWAKE_SOURCES=0x15\nWAKE_CEC_PA=0x1000\n"
               "WAKE_CEC_LA=0x4\n", repr(on))
check(m.config_values(on) == V, "parse")
check(m.without_wake(on) == base, "remove")
hand = "BOOT_ORDER=0xf41\nWAKE_SOURCES=0x150015\nWAKE_CEC_PA=0x10001000\nWAKE_CEC_LA=0x40004\n"
moved = m.with_wake(hand, V)
check(moved.count("WAKE_SOURCES") == 1 and m.config_values(moved) == V and "[all]" not in moved,
      "hand-set values (both ports) replaced by HDMI0's")

# reason
check(m.reason("ERROR: rpi-eeprom-update failed: 2\n") == "", "summary dropped")
t = m.reason("VERIFY: FAIL\nERROR: rpi-eeprom-update -d -i -f /tmp/x/pieeprom.upd timeout\n")
check(t.endswith("(the write may still be running: wait a few minutes before restarting)"), t)

# the adapters as the kernel lays them out (Pi 5, kernel 6.18): on the cec bus, as links to
# cecN inside the HDMI controller's directory. cecN has no "device" link; the controller is
# its parent, and carries of_node/compatible.
root = tempfile.mkdtemp()
atexit.register(shutil.rmtree, root, True)

def fake_sysfs(base, hdmi=(("107c701400.hdmi", "brcm,bcm2712-hdmi0"),
                            ("107c706400.hdmi", "brcm,bcm2712-hdmi1"))):
    """base/sys/bus/cec/devices/cecN -> base/sys/devices/platform/soc@107c000000/<ctl>/cecN;
    base/dev/cecN as plain files. Returns (bus dir, dev dir)."""
    bus, dev = base + "/sys/bus/cec/devices", base + "/dev"
    os.makedirs(bus); os.makedirs(dev)
    for n, (ctl, compat) in enumerate(hdmi):
        d = f"{base}/sys/devices/platform/soc@107c000000/{ctl}"
        os.makedirs(d + f"/cec{n}/power"); os.makedirs(d + "/of_node")
        for f in ("dev", "uevent"): open(d + f"/cec{n}/{f}", "w").close()
        with open(d + "/of_node/compatible", "wb") as f:
            f.write(compat.encode() + b"\0")
        os.symlink(f"../../../devices/platform/soc@107c000000/{ctl}/cec{n}", f"{bus}/cec{n}")
        open(f"{dev}/cec{n}", "w").close()
    return bus, dev

@contextlib.contextmanager
def fake_ioctl(adapters):
    """{"cec0": (pa, log_addr_mask)}: what the get ioctls report for each /dev node."""
    real = m.fcntl.ioctl
    def ioctl(fd, request, arg):
        name = os.path.basename(os.readlink(f"/proc/self/fd/{fd}"))
        pa, mask = adapters[name]
        if request == m.CEC_ADAP_G_PHYS_ADDR: arg.value = pa
        elif request == m.CEC_ADAP_G_LOG_ADDRS: arg.log_addr_mask = mask
        else: raise AssertionError(hex(request))
    m.fcntl.ioctl = ioctl
    try: yield
    finally: m.fcntl.ioctl = real

bus, dev = fake_sysfs(root)
check(not os.path.exists(root + "/sys/class"), "the fake has no /sys/class/cec at all")
check(m.CEC_SYSFS == "/sys/bus/cec/devices" and "/sys/class/cec" not in open(path).read(),
      "bus, not class")
check(not os.path.exists(bus + "/cec0/device"), "no device link in cecN")
check(m.port_of(bus + "/cec0") == 0 and m.port_of(bus + "/cec1") == 1,
      "port from the controller")
m.CEC_SYSFS, m.CEC_DEV = bus, dev
with fake_ioctl({"cec0": (0x1000, 0x0002), "cec1": (0xFFFF, 0)}):
    ports = m.read_ports()
check(ports == {0: {"pa": 0x1000, "la": 1}, 1: {"pa": 0xFFFF, "la": None}}, ports)
check(m.wake_values(ports.get(m.HDMI0))
      == {"WAKE_SOURCES": 0x15, "WAKE_CEC_PA": 0x1000, "WAKE_CEC_LA": 1},
      "HDMI0 values from cec0")
# cec1 (HDMI1) with a TV, cec0 (HDMI0) without: HDMI0 gets nothing from cec1
with fake_ioctl({"cec0": (0xFFFF, 0), "cec1": (0x2000, 0x0010)}):
    ports = m.read_ports()
check(ports[1] == {"pa": 0x2000, "la": 4} and m.wake_values(ports.get(m.HDMI0)) is None, ports)
# the other way round: adapter numbers don't decide the port, the controller does
rbus, rdev = fake_sysfs(
    tempfile.mkdtemp(dir=root),
    hdmi=(("107c706400.hdmi", "brcm,bcm2712-hdmi1"),
          ("107c701400.hdmi", "brcm,bcm2712-hdmi0")))
m.CEC_SYSFS, m.CEC_DEV = rbus, rdev
with fake_ioctl({"cec0": (0x2000, 0x0010), "cec1": (0x1000, 0x0002)}):
    ports = m.read_ports()
check(ports == {1: {"pa": 0x2000, "la": 4}, 0: {"pa": 0x1000, "la": 1}}, ports)
# another controller (not a bcm2712 HDMI) is no port; a missing /dev node is skipped
obus, odev = fake_sysfs(
    tempfile.mkdtemp(dir=root),
    hdmi=(("a.other", "vendor,thing"), ("107c706400.hdmi", "brcm,bcm2712-hdmi1")))
os.unlink(odev + "/cec1")
m.CEC_SYSFS, m.CEC_DEV = obus, odev
with fake_ioctl({"cec0": (0x1000, 2), "cec1": (0x1000, 2)}), \
        contextlib.redirect_stderr(io.StringIO()) as e:
    ports = m.read_ports()
check(ports == {} and "cec1" in e.getvalue(), (ports, e.getvalue()))
# an older kernel's cecN/device link still works
lbus = tempfile.mkdtemp(dir=root)
os.makedirs(lbus + "/cec0/device/of_node")
open(lbus + "/cec0/device/of_node/compatible", "wb").write(b"brcm,bcm2712-hdmi0\0")
check(m.port_of(lbus + "/cec0") == 0, "device link fallback")
check(m.port_of(root + "/nowhere/cec9") is None, "no such adapter")
# no adapters at all
m.CEC_SYSFS = root + "/empty"
check(m.read_ports() == {}, "no cec bus: no ports")
m.CEC_SYSFS, m.CEC_DEV = "/sys/bus/cec/devices", "/dev"

# the stubbed world
tmp = tempfile.mkdtemp()
atexit.register(shutil.rmtree, tmp, True)
m.WRITTEN, m.LOG = tmp + "/written", tmp + "/log"
m.STATE = tmp + "/state"
m.SLEEP_AFTER_RESTART = m.STATE + "/sleep-after-restart"
m.LAST_WRITE = m.STATE + "/last-write.json"
m.SLEEP_TO_RESTART = tmp + "/run/systemd/system/systemd-suspend.service.d/50-tern-cec-wake.conf"
m.UPDATER_SLEEP_BLOCK = tmp + "/40-rpi-eeprom-update-pending.conf"
m.WRITE_SLEEP_BLOCK = tmp + "/run/systemd/sleep.conf.d/39-tern-cec-wake-writing.conf"
m.NOTICE = m.STATE + "/notice-"
m.POLL_SECONDS = 0
sleeps = []
m.time.sleep = lambda s: sleeps.append(s)

def fresh(**kw):
    st = {"config": base, "readings": [{0: {"pa": 0x1000, "la": 4}}], "sleep": True,
          "pending": False, "running": 1796195647, "shipped": 1796195647, "apply": [],
          "calls": [], "apply_rc": 0,
          "show": "ExecStart={ path=/usr/bin/tern-cec-wake ; "
                  "argv[]=/usr/bin/tern-cec-wake restart ; }",
          "on_apply": None, "jobs": [], "reboot_rc": 0, "mark_at_reboot": None}
    st.update(kw)
    return st

class R:
    def __init__(self, rc=0, out="", err=""):
        self.returncode, self.stdout, self.stderr = rc, out, err

def install(st):
    def reads(report=True):
        r = st["readings"][0] if len(st["readings"]) == 1 else st["readings"].pop(0)
        return r
    m.read_ports = reads
    m.read_config = lambda: st["config"]
    m.sleep_supported = lambda: st["sleep"]
    m.pending = lambda: st["pending"]
    m.running_build = lambda: st["running"]
    m.shipped_build = lambda: st["shipped"]
    def fake_run(args, **kw):
        st["calls"].append(list(args))
        if args[:2] == ["rpi-eeprom-config", "--apply"]:
            st["apply"].append((open(args[2]).read(), kw.get("start_new_session")))
            if st["on_apply"]: st["on_apply"]()
            return R(st["apply_rc"], "",
                     "flashrom said no\nERROR: rpi-eeprom-update failed: 2\n")
        if args[:2] == ["systemctl", "list-jobs"]:
            return R(0, st["jobs"].pop(0) if st["jobs"] else "")
        if args == ["systemctl", "is-active", "sleep.target"]: return R(3, "inactive\n")
        if args == ["systemctl", "is-system-running"]:
            return R(0, st["system"].pop(0) if st.get("system") else "running\n")
        if args == ["systemctl", "--no-block", "--job-mode=replace-irreversibly", "start",
                    "reboot.target"]:
            st["mark_at_reboot"] = os.path.exists(m.SLEEP_AFTER_RESTART)
            return R(st["reboot_rc"], "", "refused\n")
        if args == ["systemctl", "daemon-reload"]: return R()
        if args[:2] == ["systemctl", "show"]: return R(0, st["show"])
        if args == ["systemctl", "start", "suspend.target"]: return R()
        raise AssertionError(args)
    m.run = fake_run
    for p in (m.LAST_WRITE, m.SLEEP_AFTER_RESTART, m.SLEEP_TO_RESTART, m.WRITE_SLEEP_BLOCK):
        with contextlib.suppress(FileNotFoundError): os.unlink(p)
    open(m.UPDATER_SLEEP_BLOCK, "w").write("[Sleep]\nAllowSuspend=no\n")
    if os.path.isdir(m.STATE):
        for n in os.listdir(m.STATE):
            if n.startswith("notice-"): os.unlink(os.path.join(m.STATE, n))

def call(fn):
    out, err = io.StringIO(), io.StringIO()
    code = 0
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try: fn()
        except SystemExit as e: code = e.code
    return code, out.getvalue(), err.getvalue()

# notices go to the journal: stderr lines starting "Notice: "
def notices(err): return [l[8:] for l in err.splitlines() if l.startswith("Notice: ")]

# the normal first boot: write, remember, make the next sleep a restart
st = fresh(); install(st)
code, out, err = call(m.watch)
check(code == 0 and out.startswith("Updated:") and "1.0.0.0" in out, (code, out, err))
check(st["apply"] == [(on, True)], "wrote HDMI0's values, without a terminal")
check(json.load(open(m.LAST_WRITE)) == V, "remembered")
check(os.path.exists(m.SLEEP_TO_RESTART)
      and "ExecStart=/usr/bin/tern-cec-wake restart" in open(m.SLEEP_TO_RESTART).read(),
      "override")
check(not os.path.exists(m.UPDATER_SLEEP_BLOCK) and not os.path.exists(m.WRITE_SLEEP_BLOCK),
      "both sleep blocks lifted once systemd runs the restart")
check(notices(err) == ["Setting up wake from the TV. Don't switch the Pi off.",
                       "Wake from the TV is set up."], err)
check(not any(c[0] == "kodi-send" for c in st["calls"]), "no Kodi")
check(open(m.WRITTEN).read() == "watch\n", "written mark")
check(signal.getsignal(signal.SIGTERM) is not signal.SIG_DFL,
      "SIGTERM handled during the write")
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# Tern's sleep block is in place during the write, and a sleep under way is waited out
st = fresh(jobs=["12 suspend.target start running\n", "12 suspend.target start running\n", ""])
install(st)
seen = {}
st["on_apply"] = lambda: seen.update(block=os.path.exists(m.WRITE_SLEEP_BLOCK))
sleeps.clear()
code, out, err = call(m.watch)
# one pause for the steady reading, two for the sleep under way
check(code == 0 and seen == {"block": True} and len(sleeps) == 3, (seen, sleeps, out, err))
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# waits for two equal readings: no TV, then no address claimed, then a first, then steady
st = fresh(readings=[{}, {0: {"pa": 0xFFFF, "la": None}}, {0: {"pa": 0x1000, "la": None}},
                     {0: {"pa": 0x2000, "la": 4}}, {0: {"pa": 0x1000, "la": 4}},
                     {0: {"pa": 0x1000, "la": 4}}])
install(st); sleeps.clear()
code, out, err = call(m.watch)
check(code == 0 and st["apply"][0][0] == on and len(sleeps) == 5, (len(sleeps), out))

# nothing written
for name, kw, text in [
    ("already set", {"config": on}, "Unchanged:"),
    ("can't sleep", {"sleep": False}, "can't put the Pi to sleep"),
    ("update waiting", {"pending": True}, "waiting for a restart"),
    ("newer bootloader", {"running": 1796195647 + 86400}, "isn't the build this system ships"),
    ("older bootloader", {"running": 1796195647 - 86400}, "isn't the build this system ships"),
    ("no build in DT", {"running": None}, "(unknown)"),
]:
    st = fresh(**kw); install(st)
    code, out, err = call(m.watch)
    told = notices(err)
    check(code == 0 and not st["apply"] and text in out
          and (told == [] if "bootloader" not in name and "build" not in name
               else len(told) == 1),
          (name, code, out, err, told))
    if name == "no build in DT": check("of unknown date" in told[0], told)
    check(os.path.exists(m.UPDATER_SLEEP_BLOCK) and not os.path.exists(m.SLEEP_TO_RESTART),
          name + ": sleep untouched")

# the same values again after a restart that didn't keep them: no second write
st = fresh(); install(st)
os.makedirs(m.STATE, exist_ok=True); json.dump(V, open(m.LAST_WRITE, "w"))
code, out, err = call(m.watch)
check(not st["apply"] and "written before" in out, out)
# but values for another input are written
st = fresh(readings=[{0: {"pa": 0x2000, "la": 4}}]); install(st)
json.dump(V, open(m.LAST_WRITE, "w"))
code, out, err = call(m.watch)
check(len(st["apply"]) == 1 and json.load(open(m.LAST_WRITE))["WAKE_CEC_PA"] == 0x2000,
      "new input written")
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# a failed write: exit 2 with the updater's reason, nothing remembered, sleep left blocked
st = fresh(apply_rc=2); install(st)
st["on_apply"] = lambda: st.update(pending=True)   # the updater marked its update
code, out, err = call(m.watch)
check(code == 2 and "flashrom said no" in err and not os.path.exists(m.LAST_WRITE), (code, err))
check(os.path.exists(m.UPDATER_SLEEP_BLOCK) and os.path.exists(m.WRITE_SLEEP_BLOCK)
      and not os.path.exists(m.SLEEP_TO_RESTART),
      "no override after a failure, both blocks kept")
check(any("could not be set up" in k for k in notices(err)), err)
signal.signal(signal.SIGTERM, signal.SIG_DFL)
st = fresh(apply_rc=2); install(st)   # refused before touching the flash (say, a downgrade)
code, out, err = call(m.watch)
check(code == 2 and not os.path.exists(m.WRITE_SLEEP_BLOCK),
      "Tern's block lifted when the flash wasn't touched")
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# systemd didn't take the override up: the updater's block stays
st = fresh(show="ExecStart={ path=/usr/lib/systemd/systemd-sleep ; }"); install(st)
code, out, err = call(m.watch)
check(len(st["apply"]) == 1 and os.path.exists(m.UPDATER_SLEEP_BLOCK)
      and os.path.exists(m.WRITE_SLEEP_BLOCK) and "stays awake" in err, ("blocks kept", err))
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# SIGTERM during the write is held off; the write finishes
st = fresh(); install(st)
st["on_apply"] = lambda: os.kill(os.getpid(), signal.SIGTERM)
code, out, err = call(m.watch)
check(code == 0 and out.startswith("Updated:") and os.path.exists(m.LAST_WRITE), (code, out))
# ... and before it, SIGTERM ends the tool
st = fresh(); install(st)
real_notify = m.notify
m.notify = lambda msg: os.kill(os.getpid(), signal.SIGTERM)
code, out, err = call(m.watch)
check(code == 0 and not st["apply"] and not os.path.exists(m.WRITE_SLEEP_BLOCK),
      "SIGTERM before the write exits and lifts Tern's block")
m.notify = real_notify
signal.signal(signal.SIGTERM, signal.SIG_DFL)

# HDMI1's half is kept: already set for both ports means unchanged
both = "BOOT_ORDER=0xf41\nWAKE_SOURCES=0x150015\nWAKE_CEC_PA=0x10001000\nWAKE_CEC_LA=0x40004\n"
st = fresh(config=both); install(st)
code, out, err = call(m.watch)
check(not st["apply"] and out.startswith("Unchanged:"), out)
st = fresh(config=both, readings=[{0: {"pa": 0x2000, "la": 1}}]); install(st)
code, out, err = call(m.watch)
check(m.config_values(st["apply"][0][0])
      == {"WAKE_SOURCES": 0x150015, "WAKE_CEC_PA": 0x10002000, "WAKE_CEC_LA": 0x40001}
      and "2.0.0.0" in out and "logical address 1" in out, (st["apply"], out))
signal.signal(signal.SIGTERM, signal.SIG_DFL)
check(m.with_hdmi1_kept({}, V) == V, "nothing to keep")

# a Tern that ships the 2026-12-15 bootloader, on a box running it: bit 6 is written too,
# once, over the values an older one had
st = fresh(config=both, running=NEW, shipped=NEW); install(st)
code, out, err = call(m.watch)
check(m.config_values(st["apply"][0][0])["WAKE_SOURCES"] == 0x150055, (st["apply"], out, err))
signal.signal(signal.SIGTERM, signal.SIG_DFL)
st = fresh(config=st["apply"][0][0], running=NEW, shipped=NEW); install(st)
code, out, err = call(m.watch)
check(not st["apply"] and out.startswith("Unchanged:"), out)
# a box the user moved to it, on a Tern that ships 2026-12-02: not written at all
st = fresh(running=NEW); install(st)
code, out, err = call(m.watch)
check(not st["apply"] and "isn't the build this system ships" in out, out)

# another build: told once, across restarts
st = fresh(running=1796195647 + 86400); install(st)
code, out, err = call(m.watch)
check(len(notices(err)) == 1 and "2026-12-03" in notices(err)[0]
      and "2026-12-02" in notices(err)[0], err)
st = fresh(running=1796195647 + 86400)
m.read_ports = lambda report=True: st["readings"][0]   # no install(): keep the notice mark
st["calls"] = []
_run = m.run
code, out, err = call(m.watch)
check(notices(err) == [], "not told twice")

# after a write, wait for the updater's processes left in Tern's unit
reads = {"n": 0}
real_open = open
def fake_open(path, *a, **kw):
    if path == "/proc/self/cgroup":
        return io.StringIO("0::/system.slice/tern-cec-wake.service\n")
    if path == "/sys/fs/cgroup/system.slice/tern-cec-wake.service/cgroup.procs":
        reads["n"] += 1
        return io.StringIO(f"{os.getpid()}\n4242\n" if reads["n"] < 3 else f"{os.getpid()}\n")
    return real_open(path, *a, **kw)
m.open = fake_open; sleeps.clear()
m.wait_for_children()
check(reads["n"] == 3 and sleeps == [2, 2], (reads, sleeps))
def fake_ssh_open(path, *a, **kw):
    if path == "/proc/self/cgroup":
        return io.StringIO("0::/user.slice/user-0.slice/session-1.scope\n")
    return real_open(path, *a, **kw)
m.open = fake_ssh_open
sleeps.clear(); m.wait_for_children()
check(sleeps == [], "not in Tern's unit (say, over SSH): no wait")
del m.open

# restart: mark, queue reboot.target directly (not logind), hold the sleep open
st = fresh(); install(st); sleeps.clear()
code, out, err = call(m.restart)
check(st["mark_at_reboot"] is True and sleeps == [m.RESTART_GRACE_SECONDS],
      (st["calls"], sleeps))
check(code == 2 and not os.path.exists(m.SLEEP_AFTER_RESTART), "no restart came: mark cleared")
st = fresh(system=["stopping\n", "stopping\n", "running\n"]); install(st); sleeps.clear()
code, out, err = call(m.restart)
check(sleeps == [m.RESTART_GRACE_SECONDS, m.POLL_SECONDS, m.POLL_SECONDS],
      ("slow shutdown waited", sleeps))
st = fresh(reboot_rc=1); install(st); sleeps.clear()
code, out, err = call(m.restart)
check(code == 2 and "refused" in err and not os.path.exists(m.SLEEP_AFTER_RESTART)
      and sleeps == [], "queue refused")
# sleep: once, straight to the target
st = fresh(); st["calls"] = []
install(st); open(m.SLEEP_AFTER_RESTART, "w").close()
code, out, err = call(m.sleep)
check(st["calls"] == [["systemctl", "start", "suspend.target"]]
      and not os.path.exists(m.SLEEP_AFTER_RESTART), st["calls"])
st = fresh(); install(st)
code, out, err = call(m.sleep)
check(st["calls"] == [], "no mark, no sleep")
st = fresh(sleep=False); install(st); open(m.SLEEP_AFTER_RESTART, "w").close()
code, out, err = call(m.sleep)
check(st["calls"] == [] and not os.path.exists(m.SLEEP_AFTER_RESTART),
      "mark cleared even when it can't sleep")

# status shows what watch would write, and only reads
def status_of(**kw):
    st = fresh(**kw); install(st)
    with contextlib.suppress(FileNotFoundError): os.unlink(m.WRITTEN)
    code, out, err = call(m.status)
    check(code == 0 and err == "", (code, err))
    check(st["calls"] == [] and not st["apply"],
          ("status runs nothing", st["calls"]))
    for f in (m.LAST_WRITE, m.WRITE_SLEEP_BLOCK, m.SLEEP_TO_RESTART, m.SLEEP_AFTER_RESTART,
              m.WRITTEN):
        check(not os.path.exists(f), "status wrote " + f)
    check(not os.path.isdir(m.STATE)
          or not [n for n in os.listdir(m.STATE) if n.startswith("notice-")], "no notice mark")
    return st, json.loads(out)

st, s = status_of(config=base)
check(s["would_write"]
      == {"WAKE_SOURCES": "0x15", "WAKE_CEC_PA": "0x1000", "WAKE_CEC_LA": "0x4"}, s)
# ... which is what watch writes for the same world
st2 = fresh(config=base); install(st2)
call(m.watch); signal.signal(signal.SIGTERM, signal.SIG_DFL)
check(m.config_values(st2["apply"][0][0])
      == {k: int(v, 16) for k, v in s["would_write"].items()}, "same as watch")
# HDMI1's half is kept in what would be written
st, s = status_of(config=both, readings=[{0: {"pa": 0x2000, "la": 1}}])
check(s["would_write"]
      == {"WAKE_SOURCES": "0x150015", "WAKE_CEC_PA": "0x10002000", "WAKE_CEC_LA": "0x40001"}, s)
for name, kw, text in [
    ("already set", {"config": on}, "Unchanged:"),
    ("can't sleep", {"sleep": False}, "can't put the Pi to sleep"),
    ("update waiting", {"pending": True}, "waiting for a restart"),
    ("other bootloader", {"running": 1796195647 + 86400}, "isn't the build this system ships"),
    ("no build in DT", {"running": None}, "(unknown)"),
    ("no TV", {"readings": [{0: {"pa": 0xFFFF, "la": None}}]}, "no TV address"),
    ("no address claimed", {"readings": [{0: {"pa": 0x1000, "la": None}}]}, "no TV address"),
    ("no HDMI0 adapter", {"readings": [{1: {"pa": 0x1000, "la": 4}}]}, "no TV address"),
]:
    st, s = status_of(**kw)
    check(s["would_write"] is None and text in s["would_write_reason"], (name, s))
# only cec1 has a TV (PA 1.0.0.0 and a logical address): nothing for HDMI0
st, s = status_of(readings=[{0: {"pa": 0xFFFF, "la": None}, 1: {"pa": 0x1000, "la": 4}}])
check(s["would_write"] is None and s["wanted"] == {}, s)
st = fresh(); install(st)
os.makedirs(m.STATE, exist_ok=True); json.dump(V, open(m.LAST_WRITE, "w"))
code, out, err = call(m.status)
check(json.loads(out)["would_write"] is None
      and "written before" in json.loads(out)["would_write_reason"], out)
os.unlink(m.LAST_WRITE)
# with the real read_config and shipped_build, status runs only "rpi-eeprom-config" (no
# option: it prints the running config) and the updater's "-l" (prints a path). Where
# /usr/bin/.rpi-eeprom-update.real exists (LibreELEC), that is the script behind the wrapper,
# which remounts /flash read-write on every call, so status must never call the wrapper.
image = os.path.join(tmp, "pieeprom.bin")
with open(image, "wb") as f:
    f.write(b"BUILD_TIMESTAMP=1796195647\n")
real_updater = os.path.join(tmp, ".rpi-eeprom-update.real")
st = fresh(); install(st)
m.read_config, m.shipped_build = real["read_config"], real["shipped_build"]
only = []
def reads_only(args, **kw):
    only.append(list(args))
    if args == ["rpi-eeprom-config"]: return R(0, base)
    if args in (["rpi-eeprom-update", "-l"], ["sh", real_updater, "-l"]):
        return R(0, image + "\n")
    raise AssertionError(args)
m.run = reads_only
# no .real file (a plain Raspberry Pi OS): the tool's own -l
m.UPDATER_REAL = os.path.join(tmp, "no-such-file")
code, out, err = call(m.status)
s = json.loads(out)
check(code == 0 and sorted(set(map(tuple, only)))
      == [("rpi-eeprom-config",), ("rpi-eeprom-update", "-l")]
      and s["shipped_bootloader"] == "2026-12-02"
      and s["would_write"]["WAKE_CEC_PA"] == "0x1000", (code, err, only))
# the .real file exists (LibreELEC): status asks it, and never the wrapper
open(real_updater, "w").close()
m.UPDATER_REAL = real_updater
only.clear()
code, out, err = call(m.status)
s = json.loads(out)
check(code == 0 and sorted(set(map(tuple, only)))
      == [("rpi-eeprom-config",), ("sh", real_updater, "-l")]
      and not any(a[:1] == ["rpi-eeprom-update"] for a in only)
      and s["shipped_bootloader"] == "2026-12-02", (code, err, only))

# status
st = fresh(config=on); install(st)
code, out, err = call(m.status)
s = json.loads(out)
check(s["wanted"] == {"WAKE_SOURCES": "0x15", "WAKE_CEC_PA": "0x1000", "WAKE_CEC_LA": "0x4"}
      and s["current"] == s["wanted"] and s["running_bootloader"] == "2026-12-02"
      and s["ports"]["0"] == {"pa": "1.0.0.0", "la": 4}, s)

# usage
sys.argv = ["tern-cec-wake", "enable"]
code, out, err = call(m.main)
check(code == 1 and "tern-cec-wake watch" in err, "old commands gone")
print(f"all {ok} checks passed")
