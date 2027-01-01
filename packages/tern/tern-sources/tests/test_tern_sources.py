#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-sources, in a temporary tree with a fake systemctl that records its
calls: nothing is mounted, nothing outside the tree is touched. Self-contained: not
installed into the image.

    python3 -I -B packages/tern/tern-sources/tests/test_tern_sources.py

Prints "all N checks passed".
"""
import importlib.machinery
import importlib.util
import os
import stat
import sys
import tempfile

here = os.path.dirname(os.path.abspath(__file__))
path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    here, "..", "scripts", "tern-sources")
loader = importlib.machinery.SourceFileLoader("tsrc", path)
spec = importlib.util.spec_from_loader("tsrc", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
ok = 0
PASSWORD = "s3cr3t-Pa55 word"


def check(cond, what):
    global ok
    if not cond:
        raise SystemExit("FAIL: " + str(what))
    ok += 1


tmp = tempfile.TemporaryDirectory()
root = tmp.name
m.CONF = root + "/conf"
m.SECRETS = root + "/secrets"
m.SEED = root + "/seed"
m.UNITDIR = root + "/units"
m.RUNDIR = root + "/run"
m.MOUNTINFO = root + "/mountinfo"
m.FOLDERROOT = root + "/network"
m.CREATED = root + "/cache/created"
sleeps = []
m.time.sleep = lambda secs: sleeps.append(secs)
calls = []
fail_on = []
hook = []
out_lines = []


class Run:
    def __init__(self, rc):
        self.returncode = rc


def fake_run(cmd, timeout=None, check=False):
    assert cmd[0] == "fake-systemctl", cmd
    calls.append(cmd[1:])
    if hook and hook[0][0] == cmd[1]:
        hook.pop(0)[1](cmd[1:])
    return Run(1 if cmd[1] in fail_on else 0)


m.SYSTEMCTL = ["fake-systemctl"]
m.subprocess.run = fake_run
m.log = lambda text: out_lines.append(text)


def write(p, text, mode=0o600):
    with open(p, "w") as f:
        f.write(text)
    os.chmod(p, mode)


def apply():
    del calls[:]
    del out_lines[:]
    rc = m.apply()
    return rc


def units():
    return sorted(os.listdir(m.UNITDIR)) if os.path.isdir(m.UNITDIR) else []


def errors():
    with open(m.RUNDIR + "/errors") as f:
        return [line.rstrip("\n").split("\t") for line in f]


def mode(p):
    return stat.S_IMODE(os.stat(p).st_mode)


def text(p):
    with open(p) as f:
        return f.read()


write(m.MOUNTINFO, "", 0o644)  # nothing is mounted unless a test says so

NFS = "ro,nosuid,nodev,noexec,noatime,soft,timeo=50,retrans=1,nolock,retry=0"
SMB = "ro,nosuid,nodev,noexec,noatime,soft,%s,nobrl,echo_interval=2"

# --- the options, in one place, read-only
check(m.options_for("nfs", None) == NFS, "nfs options")
check(m.options_for("smb", None) == SMB % "guest", "smb guest options")
check(m.options_for("smb", "/run/x.cred") == SMB % "credentials=/run/x.cred", "smb cred")
check(m.base_options().split(",")[0] == "ro", "ro first")
orig = m.base_options
for bad in ("rw,nosuid", "ro,rw", "nosuid,ro", "ro,rw=1"):
    m.base_options = lambda bad=bad: bad
    try:
        m.options_for("nfs", None)
        check(False, "refused " + bad)
    except RuntimeError:
        check(True, "read-only assert " + bad)
m.base_options = orig

# --- the unit name is systemd's own escaping
check(m.unit_base("films") == "storage-network-films", "plain name")
check(m.unit_base("box-sets") == "storage-network-box\\x2dsets", "- escaped")
check(m.unit_base("a_b.c") == "storage-network-a_b.c", "_ and . kept")

# --- no list at all: nothing written but the empty errors file
check(apply() == 0, "empty run ok")
check(calls == [], "empty run: no systemctl")
check(units() == [], "empty run: no units")
check(errors() == [], "empty errors file")
check(mode(m.RUNDIR + "/errors") == 0o644, "errors mode")

# --- the seed is used when there is no user's file
write(m.SEED, """# seed
[films]
type=nfs
host=nas.example
path=/srv/films

[box-sets]
type=smb
host=files.example
path=media/box-sets
""", 0o644)
check(apply() == 0, "seed run ok")
check(units() == ["storage-network-box\\x2dsets.automount", "storage-network-box\\x2dsets.mount",
                  "storage-network-films.automount", "storage-network-films.mount"],
      "seed units")
films = text(m.UNITDIR + "/storage-network-films.mount")
check("What=nas.example:/srv/films\n" in films, "nfs What")
check("Where=/storage/network/films\n" in films, "Where")
check("Type=nfs\n" in films and "Options=" + NFS + "\n" in films, "nfs Type, Options")
check("Description=Network media share films, read-only (tern-sources)\n" in films, "desc")
check("TimeoutSec=10\n" in films and "StartLimitIntervalSec=0\n" in films, "timeouts")
check("DefaultDependencies=no\n" in films
      and "After=network.target tern-share-wait.service\n" in films, "deps")
check("Wants=tern-share-wait.service\n" in films, "mount wants the network wait")
box = text(m.UNITDIR + "/storage-network-box\\x2dsets.mount")
check("What=//files.example/media/box-sets\n" in box, "smb What")
check("Type=cifs\n" in box and "Options=" + SMB % "guest" + "\n" in box, "smb guest")
auto = text(m.UNITDIR + "/storage-network-films.automount")
check("Where=/storage/network/films\n" in auto and "TimeoutIdleSec=600\n" in auto, "automount")
check("[Install]\nWantedBy=tern.target\n" in auto, "automount install")
check("tern-share-wait" not in auto, "automount doesn't wait for the network")

# --- the wait itself, and that only the mounts are ordered after it
units_dir = os.path.join(here, "..", "system.d")
for unit, before, timeout in (("tern-network-wait.service", True, 10), ("tern-share-wait.service", False, 30)):
    wait = text(os.path.join(units_dir, unit)).split("\n")
    for line in ("DefaultDependencies=no", "After=connman.service", "Conflicts=shutdown.target",
                 "ConditionPathExists=!/dev/.kernel_ipconfig",
                 "ConditionPathExists=!/storage/.config/tern-no-network-wait",
                 "Type=oneshot", "RemainAfterExit=yes",
                 "ExecStart=-/usr/sbin/connmand-wait-online --timeout=%d" % timeout):
        check(line in wait, "%s: %s" % (unit, line))
    # the 30 s wait has no [Install]: tern.target must not wait for it
    check(("WantedBy=tern.target" in wait) == before, unit + ": WantedBy=tern.target only for the 10 s one")
    # the 10 s wait stays before network-online.target (Samba); the 30 s one holds up no one
    check(("Before=network-online.target" in wait) == before, unit + ": Before=network-online")
warm_unit = text(os.path.join(units_dir, "tern-sources-warm.service")).split("\n")
for line in ("Type=simple", "ExecStart=/usr/bin/tern-sources warm", "WantedBy=tern.target",
             "After=tern-sources.service"):
    check(line in warm_unit, "warm unit: " + line)
check(not any(l.startswith(("Before=", "Requires=", "RequiredBy=", "Wants=")) or
              ("share-wait" in l and not l.startswith("#")) for l in warm_unit),
      "warm unit: nothing waits for it, it requires nothing, no order against the wait")
for other in (os.path.join(units_dir, "tern-sources.service"),
              os.path.join(here, "..", "..", "tern-shell", "system.d", "tern-shell.service")):
    directives = [l for l in text(other).split("\n") if not l.startswith("#")]
    check("tern-share-wait" not in "\n".join(directives), "no network wait in " + other)
check("Description=Network media share films, mounted on first access (tern-sources)\n"
      in auto, "automount desc")
check(calls == [["daemon-reload"], ["start", "storage-network-films.automount",
                                    "storage-network-box\\x2dsets.automount"]]
      or calls == [["daemon-reload"], ["start", "storage-network-box\\x2dsets.automount",
                                       "storage-network-films.automount"]], "start calls")
check(os.listdir(m.RUNDIR) == ["errors"], "no credentials for guests")
for f in units():
    if f.endswith(".mount"):
        opts = [l for l in text(m.UNITDIR + "/" + f).split("\n") if l.startswith("Options=")]
        check(len(opts) == 1 and opts[0].split("=")[1].split(",")[0] == "ro"
              and "rw" not in opts[0].split("=")[1].split(","), "ro in " + f)

# --- idempotent: the same run does nothing, visibly
snapshot = {f: text(m.UNITDIR + "/" + f) for f in units()}
check(apply() == 0, "second run ok")
check(calls == [] and out_lines == [], "second run: no calls, no output")
check({f: text(m.UNITDIR + "/" + f) for f in units()} == snapshot, "second run: same units")

# --- the user's file wins, even empty: everything goes, mount before automount
write(m.CONF, "")
check(apply() == 0, "empty user file")
check(units() == [], "empty user file removes all units")
stops = [c for c in calls if c[0] == "stop"]
check(len(stops) == 4, "four stops")
for i in range(0, 4, 2):
    check(stops[i][1].endswith(".mount") and stops[i + 1][1] == stops[i][1][:-5] + "automount",
          "mount stopped before its automount")
check(calls[-1] == ["daemon-reload"], "reload last")

# --- a user and a password: credentials file
write(m.CONF, """[nas]
type=smb
host=files.example
path=media
user=me
""")
write(m.SECRETS, "[nas]\npassword=%s\n[other]\npassword=x\n" % PASSWORD)
check(apply() == 0, "smb with user")
cred = m.RUNDIR + "/nas.cred"
check(text(cred) == "username=me\npassword=%s\n" % PASSWORD, "credentials content")
check(mode(cred) == 0o600, "credentials mode 600")
check(os.stat(cred).st_uid == os.getuid(), "credentials owner")
nas = text(m.UNITDIR + "/storage-network-nas.mount")
check("Options=" + SMB % ("credentials=" + m.RUNDIR + "/nas.cred") + "\n" in nas, "cred option")
check(",guest," not in nas, "no guest with a user")
check(PASSWORD not in nas and PASSWORD not in "".join(out_lines), "password in no unit, no log")
check(not any(PASSWORD in " ".join(c) for c in calls), "password in no call")
check(not [f for f in os.listdir(m.RUNDIR) if ".tmp" in f], "no temporary files left")
check(apply() == 0 and calls == [] and out_lines == [], "unchanged: nothing")

# --- a changed password: the source is stopped and started again
write(m.SECRETS, "[nas]\npassword=other\n")
check(apply() == 0, "password changed")
check(text(cred) == "username=me\npassword=other\n", "new credentials")
check(["stop", "storage-network-nas.mount"] in calls, "changed: mount stopped")
check(calls[-1] == ["start", "storage-network-nas.automount"], "changed: started again")
# a changed host
write(m.CONF, text(m.CONF).replace("files.example", "files2.example"))
check(apply() == 0, "host changed")
check("What=//files2.example/media\n" in text(m.UNITDIR + "/storage-network-nas.mount"),
      "new What")
check(["stop", "storage-network-nas.automount"] in calls, "changed host: stopped")
# user removed: guest again, credentials gone
write(m.CONF, "[nas]\ntype=smb\nhost=files2.example\npath=media\n")
check(apply() == 0, "user removed")
check(not os.path.exists(cred), "credentials removed with the user")
check("guest" in text(m.UNITDIR + "/storage-network-nas.mount"), "guest again")
# user set again then the source removed
write(m.CONF, "[nas]\ntype=smb\nhost=files2.example\npath=media\nuser=me\n")
check(apply() == 0 and os.path.exists(cred), "user set again")
write(m.CONF, "")
check(apply() == 0, "source removed")
check(not os.path.exists(cred) and units() == [], "credentials and units removed")

# --- a source with no password set: an empty one
write(m.SECRETS, "")
write(m.CONF, "[nas]\ntype=smb\nhost=files.example\npath=media\nuser=me\n")
check(apply() == 0 and text(cred) == "username=me\npassword=\n", "no password: empty")

# --- strict validation: each of these is skipped, with a reason and no password
write(m.SECRETS, "[nas]\npassword=%s\n" % PASSWORD)
good = "type=nfs\nhost=nas.example\npath=/srv/x\n"
cases = [
    ("[a b]\n" + good, "a b"),
    ("[.hidden]\n" + good, ".hidden"),
    ("[-x]\n" + good, "-x"),
    ("[" + "a" * 49 + "]\n" + good, "a" * 49),
    ("[]\n" + good, ""),
    ("[x]\ntype=ftp\nhost=h\npath=/p\n", "x"),
    ("[x]\nhost=h\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=-o\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=h,rw\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=h h\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=nas.example:2049\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=1.2.3.999\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost=h\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a/../b\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a//b\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a,rw\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a b\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a%n\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/a\\x20\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/p\nuser=me\n", "x"),
    ("[x]\ntype=nfs\nhost=h\npath=/p\noptions=rw\n", "x"),
    ("[x]\ntype=nfs\ntype=smb\nhost=h\npath=/p\n", "x"),
    ("[x]\ntype=smb\nhost=h\npath=s\nuser=\n", "x"),
    ("[x]\ntype=smb\nhost=h\npath=s\nuser=a\x01b\n", "x"),
    ("[x]\ntype=smb\nhost=fe80::1\npath=s\n", "x"),
    ("[x]\ntype=nfs\nhost=fe80::1%eth0\npath=/p\n", "x"),
    ("[x]\ntype=nfs\nhost\n", "x"),
    ("[x\ntype=nfs\n", "-"),
    ("type=nfs\n", "-"),
]
for conf, name in cases:
    write(m.CONF, conf)
    check(apply() == 0, "invalid run ok: " + repr(conf))
    check(units() == [] and not os.path.exists(cred), "invalid: nothing written: " + repr(conf))
    errs = errors()
    check(errs and all(len(e) == 2 and e[1] for e in errs), "invalid: reason: " + repr(conf))
    check(any(e[0] == name for e in errs) or name == "", "invalid: named: " + repr(conf))
    check(PASSWORD not in open(m.RUNDIR + "/errors").read(), "no password in errors")
    check(mode(m.RUNDIR + "/errors") == 0o644, "errors mode")
# a control character in a name never reaches the report
write(m.CONF, "[a\tb]\n" + good)
apply()
check(errors()[0][0] == "a?b" and "\t" not in errors()[0][0], "control character hidden")
# a bad password section invalidates its source, without the password in the reason
write(m.CONF, "[nas]\ntype=smb\nhost=files.example\npath=media\nuser=me\n")
write(m.SECRETS, "[nas]\npassword=a\npassword=%s\n" % PASSWORD)
apply()
check(units() == [] and errors()[0][0] == "nas" and PASSWORD not in open(
    m.RUNDIR + "/errors").read(), "bad secrets entry: skipped, no password")
write(m.SECRETS, "[nas]\npassword=a\n[nas]\npassword=b\n")
apply()
check(units() == [], "a password set in two sections: skipped")
write(m.SECRETS, "[nas]\npassword=%s\n" % ("p" * 300))
apply()
check(units() == [] and ("p" * 20) not in open(m.RUNDIR + "/errors").read(),
      "a too long password: skipped")

# --- duplicates: both refused, once; a good one beside them is kept
write(m.CONF, "[a]\n" + good + "[b]\n" + good + "[a]\n" + good + "[a]\n" + good)
apply()
check(units() == ["storage-network-b.automount", "storage-network-b.mount"],
      "duplicate names: only the unique one")
check(errors() == [["a", "the name is used more than once"]], "duplicate reported once")

# --- an invalid entry is skipped while valid ones stay; fixing it adds it
write(m.CONF, "[ok]\n" + good + "[bad]\ntype=nfs\nhost=h h\npath=/p\n")
apply()
check(units() == ["storage-network-ok.automount", "storage-network-ok.mount"], "good stays")
check([e[0] for e in errors()] == ["bad"], "bad reported")
write(m.CONF, "[ok]\n" + good + "[bad]\ntype=nfs\nhost=h\npath=/p\n")
apply()
check(len(units()) == 4 and errors() == [], "fixed entry added, errors cleared")
check(calls == [["daemon-reload"], ["start", "storage-network-bad.automount"]],
      "only the new one started")

# --- accepted: IPv4, IPv6 for nfs, comments, CRLF, blank lines, key spacing
write(m.CONF, "# c\r\n; c\r\n\r\n[v4]\r\n type = nfs \r\nhost=192.0.2.7\r\npath=/a/b\r\n"
      "[v6]\ntype=nfs\nhost=2001:db8::1\npath=srv\n[x.y_z-1]\ntype=smb\nhost=h\npath=/s/\n")
check(apply() == 0 and errors() == [], "accepted forms")
check("What=192.0.2.7:/a/b\n" in text(m.UNITDIR + "/storage-network-v4.mount"), "ipv4")
check("What=[2001:db8::1]:/srv\n" in text(m.UNITDIR + "/storage-network-v6.mount"), "ipv6")
check("What=//h/s\n" in text(m.UNITDIR + "/storage-network-x.y_z\\x2d1.mount"), "smb slash")

# --- a file that is not text changes nothing and fails
before = {f: text(m.UNITDIR + "/" + f) for f in units()}
with open(m.CONF, "wb") as f:
    f.write(b"[a]\n\0\n")
check(apply() == 1, "a NUL: failure")
check({f: text(m.UNITDIR + "/" + f) for f in units()} == before and calls == [],
      "a NUL: nothing changed")
check(errors()[0][0] == "-", "a NUL: reported")
os.unlink(m.CONF)
os.unlink(m.SECRETS)

# --- units tern-sources didn't write are left alone
write(m.UNITDIR + "/storage-network-foreign.mount", "[Mount]\nWhat=x\n", 0o644)
apply()
check(os.path.exists(m.UNITDIR + "/storage-network-foreign.mount"), "foreign unit kept")

# --- systemctl failing: reported, exit 1, files still in place
os.unlink(m.UNITDIR + "/storage-network-foreign.mount")
write(m.CONF, "[late]\n" + good)
fail_on.append("start")
check(apply() == 1, "start fails: exit 1")
check(os.path.exists(m.UNITDIR + "/storage-network-late.automount"), "files still written")
fail_on.remove("start")

# --- a value ending in a line break is not valid (fullmatch, not `$`)
check(m.check_host("nas.example\n", "nfs") is not None, "host with a trailing newline")
check(m.check_host("nas.example", "nfs") is None, "host without one")
check(m.check_path("/srv/x\n") is not None, "path with a trailing newline")
check(m.check_path("/srv/x") is None, "path without one")
check(m.NAME_RE.fullmatch("films\n") is None and m.NAME_RE.fullmatch("films"),
      "name with a trailing newline")
check(m.DNS_RE.fullmatch("h\n") is None and m.PATH_RE.fullmatch("/a\n") is None,
      "DNS_RE and PATH_RE")
check(m.NAME_RE.fullmatch("") is None and m.PATH_RE.fullmatch("") is None, "empty")

# --- a change made during a run is picked up by another pass
write(m.CONF, "[first]\n" + good)
second = "[first]\n" + good + "[second]\n" + good
hook.append(("start", lambda c: write(m.CONF, second)))
check(apply() == 0, "change during the run: ok")
check("storage-network-second.automount" in units(), "change during the run: second pass")
check(["start", "storage-network-second.automount"] in calls, "second pass starts it")
check(any("changed during the run" in l for l in out_lines), "second pass logged")
check(apply() == 0 and calls == [], "then stable")
# a file that keeps changing is read at most 1 + 3 times
real_once = m.apply_once
n = []


def churn():
    n.append(1)
    write(m.CONF, "# %d\n" % len(n))
    return real_once()


m.apply_once = churn
apply()
m.apply_once = real_once
check(len(n) == 1 + m.EXTRA_PASSES, "a file that keeps changing: bounded passes")
write(m.CONF, "")
apply()
check(units() == [], "cleaned up")

# --- a busy mount is kept, reported, and retried
def mountinfo(*mounts):
    lines = []
    for where, fstype in mounts:
        lines.append("36 25 0:31 / %s rw - %s src rw" % (where, fstype))
    write(m.MOUNTINFO, "\n".join(lines) + "\n", 0o644)
write(m.CONF, "[busy]\n" + good + "[plain]\n" + good)
apply()
write(m.SECRETS, "")
mountinfo(("/storage/network/busy", "autofs"), ("/storage/network/busy", "nfs4"),
          ("/storage/network/plain", "autofs"))
write(m.CONF, "")
fail_on.append("stop")
check(apply() == 1, "busy source and a stop failing: exit 1")
fail_on.remove("stop")
check(units() == ["storage-network-busy.automount", "storage-network-busy.mount"],
      "busy source: units kept, the idle one removed")
check(errors() == [["busy", "still mounted: busy"]], "busy source reported")
check(["stop", "storage-network-busy.automount"] not in calls, "busy: automount not stopped")
check(["stop", "storage-network-plain.automount"] in calls, "idle: stopped")
# retry: still busy
check(apply() == 0 and errors() == [["busy", "still mounted: busy"]]
      and len(units()) == 2, "retried, still busy")
# a busy credentials file is kept too
write(m.CONF, "[busy]\ntype=smb\nhost=h\npath=s\nuser=me\n")
os.unlink(m.UNITDIR + "/storage-network-busy.mount")
os.unlink(m.UNITDIR + "/storage-network-busy.automount")
mountinfo()
check(apply() == 0, "smb source with a user")
write(m.CONF, "")
mountinfo(("/storage/network/busy", "cifs"))
check(apply() == 0 and os.path.exists(m.RUNDIR + "/busy.cred"), "busy: credentials kept")
check(len(units()) == 2, "busy smb: units kept")
# a changed busy source is not rewritten
write(m.CONF, "[busy]\ntype=smb\nhost=h2\npath=s\nuser=me\n")
apply()
check("What=//h/s\n" in text(m.UNITDIR + "/storage-network-busy.mount"),
      "changed and busy: old units kept")
check(errors() == [["busy", "still mounted: busy"]], "changed and busy: reported")
# idle again: the removal goes through
mountinfo(("/storage/network/busy", "autofs"))
write(m.CONF, "")
check(apply() == 0 and units() == [] and not os.path.exists(m.RUNDIR + "/busy.cred")
      and errors() == [], "no longer busy: removed")
# unreadable mountinfo counts as mounted
write(m.CONF, "[x]\n" + good)
apply()
os.unlink(m.MOUNTINFO)
write(m.CONF, "")
apply()
check(len(units()) == 2 and errors() == [["x", "still mounted: busy"]],
      "no mountinfo: kept")
m.MOUNTINFO = root + "/mountinfo"
mountinfo()
apply()
check(units() == [], "mountinfo back: removed")

# --- the folders: made first, removed only when Tern made them, nothing is mounted, empty
def folders():
    return sorted(os.listdir(m.FOLDERROOT)) if os.path.isdir(m.FOLDERROOT) else []


def created():
    return sorted(text(m.CREATED).split()) if os.path.exists(m.CREATED) else []


mountinfo()
os.makedirs(m.FOLDERROOT + "/old")  # one Tern didn't make
write(m.CONF, "[old]\n" + good + "\n[new]\n" + good + "\n[gone]\n" + good)
check(apply() == 0 and folders() == ["gone", "new", "old"], "folders made")
check(created() == ["gone", "new"], "only the ones made are recorded: %s" % created())
write(m.CONF, "[new]\n" + good)
check(apply() == 0 and folders() == ["new", "old"] and created() == ["new"],
      "a removed source's empty folder goes; the one Tern didn't make stays")
# non-empty: stays, and leaves the record
write(m.CONF, "")
write(m.FOLDERROOT + "/new/file", "x", 0o644)
check(apply() == 0 and folders() == ["new", "old"] and created() == [], "non-empty: kept, forgotten")
os.unlink(m.FOLDERROOT + "/new/file")
check(apply() == 0 and folders() == ["new", "old"], "forgotten: not removed later")
os.rmdir(m.FOLDERROOT + "/new")
# mounted: kept and tried again
write(m.CONF, "[mnt]\n" + good)
apply()
check(created() == ["mnt"], "mnt recorded")
write(m.CONF, "")
mountinfo(("/storage/network/mnt", "nfs4"))
apply()
check("mnt" in folders() and created() == ["mnt"], "mounted: the folder stays")
mountinfo()
apply()
check("mnt" not in folders() and created() == [], "unmounted: it goes")
# a symlink or a file of that name is never touched
open(m.CREATED, "w").write("link\nfile\n../etc\n")
os.symlink(root, m.FOLDERROOT + "/link")
write(m.FOLDERROOT + "/file", "x", 0o644)
apply()
check(os.path.islink(m.FOLDERROOT + "/link") and os.path.isfile(m.FOLDERROOT + "/file")
      and created() == [], "link and file kept, record cleaned")
os.unlink(m.FOLDERROOT + "/link")
os.unlink(m.FOLDERROOT + "/file")

# --- the record can't be written (full or read-only /storage): the units are still made
real_created = m.CREATED
write(root + "/notadir", "x", 0o644)
m.CREATED = root + "/notadir/created"
write(m.CONF, "[rec]\n" + good)
mountinfo()
check(apply() == 0 and "storage-network-rec.automount" in units(), "unwritable record: units made")
check(any("can't record" in l for l in out_lines), "unwritable record: logged")
check(calls and calls[0] == ["daemon-reload"], "unwritable record: the automounts are started")
m.CREATED = real_created
write(m.CONF, "")
apply()

# --- warm: mounts what isn't mounted, a few rounds, bounded
write(m.CONF, "[a]\n" + good + "\n[b]\n" + good)
apply()
mountinfo(("/storage/network/a", "nfs4"))
del calls[:]
del sleeps[:]
check(m.warm() == 0, "warm")
check(calls == [["start", "storage-network-b.mount"]] * m.WARM_ROUNDS,
      "warm starts only what isn't mounted, in bounded rounds: %s" % calls)
check(len(sleeps) == m.WARM_ROUNDS - 1, "warm: waits between rounds")
mountinfo(("/storage/network/a", "nfs4"), ("/storage/network/b", "nfs4"))
del calls[:]
check(m.warm() == 0 and calls == [], "warm: all mounted, nothing started")
m.WARM_MAX = 0
mountinfo()
del calls[:]
check(m.warm() == 0 and calls == [], "warm: the time limit holds")
m.WARM_MAX = 90
write(m.CONF, "")
apply()

# --- the script is a script
check(m.main(["tern-sources", "apply"]) in (0, 1), "main apply")
check(m.main(["tern-sources", "warm"]) == 0, "main warm")
check(m.main(["tern-sources"]) == 2 and m.main(["tern-sources", "x"]) == 2, "usage")

# --- the units that watch the list and the passwords: a file each (one unit with both loses
# the list's changes while there is no passwords' file), both starting the service, both
# enabled, and no limit on its starts
units = os.path.join(here, "..", "system.d")
recipe = open(os.path.join(here, "..", "package.mk"), encoding="utf-8").read()
watched = {}
for unit in sorted(u for u in os.listdir(units) if u.endswith(".path")):
    lines = open(os.path.join(units, unit), encoding="utf-8").read().splitlines()
    files = [v for v in lines if v.startswith(("PathChanged=", "PathModified="))]
    check(len(files) == 1, "one file watched by " + unit)
    starts = [v[5:] for v in lines if v.startswith("Unit=")] or [unit[:-5] + ".service"]
    check(starts == ["tern-sources.service"], unit + " starts the service")
    check("enable_service %s\n" % unit in recipe, unit + " enabled")
    watched[files[0].partition("=")[2]] = unit
check(sorted(watched) == ["/storage/.config/tern-sources.conf",
                          "/storage/.config/tern-sources.secrets"], "both files watched")
service = open(os.path.join(units, "tern-sources.service"), encoding="utf-8").read()
check("\nStartLimitIntervalSec=0\n" in service, "the service's starts unlimited")

print("all %d checks passed" % ok)
