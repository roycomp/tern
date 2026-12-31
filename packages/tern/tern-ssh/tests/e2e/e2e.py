#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""The file shares end to end (ADR-0025), inside run.sh's container only: it writes to
/storage, /etc and /usr. The box's own files at the box's paths: tern-ssh, the drop-in's
smbd command line, Tern's smb.conf, and LibreELEC's samba-config and samba.conf; a real
smbd, asked by a real smbclient. Prints "all N checks passed".
"""
import os
import shlex
import shutil
import subprocess
import sys
import time

REPO = "/repo"
PKG = REPO + "/packages/tern/tern-ssh"
SAMBA = REPO + "/libreelec/packages/network/samba"
if not os.path.exists("/run/.containerenv") or not os.path.isdir(PKG):
    sys.exit("e2e.py: run it through run.sh")

ok = 0


def check(cond, what):
    global ok
    if not cond:
        raise SystemExit("FAIL: " + str(what))
    ok += 1


def run(argv, stdin="", env=None, good=True):
    e = dict(os.environ, LANG="C.UTF-8", LC_ALL="C.UTF-8", **(env or {}))
    r = subprocess.run(argv, input=stdin, capture_output=True, text=True, env=e, timeout=60)
    if good and r.returncode:
        raise SystemExit("FAIL: %r: %d %s %s" % (argv, r.returncode, r.stdout, r.stderr))
    return r


def put(src, dst, mode=0o644):
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    shutil.copyfile(src, dst)
    os.chmod(dst, mode)


def write(path, text, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.exists(path):
        os.chmod(path, 0o600)
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, mode)


def crypt(password, salt):
    return run(["openssl", "passwd", "-6", "-salt", salt, "-stdin"], password + "\n").stdout.strip()


def shadow(path, password, salt):
    write(path, "root:%s:::::::\nnobody:*:::::::\n" % crypt(password, salt), 0)


def nt_hash(password):
    return run(["python3", "-I", "-B", PKG + "/scripts/nt-hash.py"], password + "\n").stdout


# ---- the box -----------------------------------------------------------------------------

put(PKG + "/scripts/tern-ssh", "/usr/bin/tern-ssh", 0o755)
os.symlink("/usr/bin/busybox", "/usr/bin/cryptpw")
put(REPO + "/distributions/Tern/packages/samba/config/smb.conf", "/etc/samba/smb.conf")
put(SAMBA + "/scripts/samba-config", "/usr/lib/samba/samba-config", 0o755)
put(SAMBA + "/default.d/samba.conf", "/usr/share/services/samba.conf")
for d in (".cache/services", ".config", ".update", "videos", "backup", "logfiles"):
    os.makedirs("/storage/" + d, exist_ok=True)
os.makedirs("/run/samba", exist_ok=True)
write("/storage/.config/secret.conf", "key=1\n", 0o600)

DEFAULT = "tern"
write("/usr/share/tern-ssh/default-password", DEFAULT + "\n", 0o600)
write("/usr/share/tern-ssh/default-nt-hash", nt_hash(DEFAULT), 0o600)
# an installed box on the public default: its root line predates the image's (another salt)
shadow("/usr/cache/shadow", DEFAULT, "imagesalt0000001")
shadow("/storage/.cache/shadow", DEFAULT, "boxsalt000000001")

# the drop-in's command lines, as systemd reads them
dropin = open(PKG + "/system.d/smbd.service.d/10-tern-login.conf").read().replace("\\\n", " ")
pre = [l.split("=", 1)[1].lstrip("-") for l in dropin.splitlines() if l.startswith("ExecStartPre=")]
start = [l.split("=", 1)[1] for l in dropin.splitlines() if l.startswith("ExecStart=")]
check(start[0] == "" and len(start) == 2 and pre == ["/usr/bin/tern-ssh samba-sync"],
      "the drop-in replaces ExecStart and syncs first: %r %r" % (pre, start))
SMBD = shlex.split(start[1])


# what tern-shell's children are left with (CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH)
LIMITED = ["setpriv", "--bounding-set=-all,+dac_override,+dac_read_search", "--inh-caps=-all"]


def tern_ssh(*args, stdin="", good=True, limited=False):
    argv = ["busybox", "sh", "/usr/bin/tern-ssh", *args]
    return run(LIMITED + argv if limited else argv, stdin, good=good)


def samba_config():
    run(["busybox", "sh", "/usr/lib/samba/samba-config"])
    run(["busybox", "pkill", "-HUP", "smbd"], good=False)
    time.sleep(1)


# ---- the client ---------------------------------------------------------------------------

SERVER = "127.0.0.1"


def smb(share, user, password, command="ls", extra=()):
    """smbclient as user (None: anonymous); share None: the list of shares."""
    argv = ["smbclient"]
    argv += ["-L", "//" + SERVER] if share is None else ["//%s/%s" % (SERVER, share), "-c", command]
    argv += ["-U", "%" if user is None else user, *extra]
    env = {} if user is None else {"PASSWD": password}
    r = run(argv, env=env, good=False)
    return r.returncode, r.stdout + r.stderr


DENIED = ("NT_STATUS_ACCESS_DENIED", "NT_STATUS_LOGON_FAILURE")


def refused(share, user, password, what, extra=()):
    code, out = smb(share, user, password, extra=extra)
    # an anonymous client asks IPC$ about DFS first: refused there, it drops the line
    # before it gets to the share (the share's own refusal: the msdfs part below)
    want = DENIED + (("NT_STATUS_CONNECTION_DISCONNECTED",) if user is None and STRICT is False
                     else ())
    check(code != 0 and any(s in out for s in want),
          "%s: %s as %r is refused: %d %s" % (what, share or "the list", user, code, out))


def allowed(share, password, what, extra=()):
    code, out = smb(share, "root", password, extra=extra)
    check(code == 0, "%s: root on %s: %s" % (what, share or "the list", out))
    return out


SHARES = ["Update", "Videos", "Configfiles", "Logfiles", "Backup"]
STRICT = False


def start_smbd(*more):
    run(SMBD + ["--configfile=/run/samba/smb.conf", *more])  # the box's compiled default
    for _ in range(50):
        if "NT_STATUS_CONNECTION_REFUSED" not in smb(None, "root", DEFAULT)[1]:
            break
        time.sleep(0.2)


def no_guests(what, shares=SHARES):
    refused(None, None, "", what)
    refused(None, "guest", "", what)
    refused(None, "nobody", "x", what)
    refused(None, "root", "", what)
    refused(None, "root", "wrong-password", what)
    refused(None, "someone", "tern", what)
    for share in shares + ["IPC$"]:
        refused(share, None, "", what)
        refused(share, "guest", "", what)
    for share in shares:
        refused(share, "root", "wrong-password", what)


def nobody_logs_in(what, *passwords):
    no_guests(what)
    for pw in passwords:
        refused(None, "root", pw, what)
        refused("Configfiles", "root", pw, what)


def read_and_write(share, path, password, what):
    write("/tmp/up", "from the client\n")
    code, out = smb(share, "root", password, "put /tmp/up up.txt; get up.txt /tmp/down")
    check(code == 0, "%s: write and read on %s: %s" % (what, share, out))
    check(open(path + "/up.txt").read() == open("/tmp/down").read() == "from the client\n",
          "%s: the file is on the box and came back" % what)
    check(smb(share, "root", password, "del up.txt")[0] == 0 and not os.path.exists(path + "/up.txt"),
          "%s: deleted" % what)


def status():
    return tern_ssh("status", limited=True).stdout


# ---- start, as the box does: samba-config, then smbd.service --------------------------------

run(["busybox", "sh", "/usr/lib/samba/samba-config"])
generated = open("/run/samba/smb.conf").read()
check("map to guest = Bad User" in generated,
      "LibreELEC's samba-config, with its default SAMBA_SECURE=false, asks for guests")
run(["busybox", "sh", "/usr/bin/tern-ssh", "samba-sync"])
start_smbd()

check("CapEff:\t0000000000000006" in run(LIMITED + ["busybox", "grep", "CapEff", "/proc/self/status"]).stdout,
      "the limited calls have those two capabilities only")
what = "an updated box on the default password"
check(status() == "ssh=off\npassword=default\nsharing=ready\n", "status: %r" % status())
no_guests(what)
listing = allowed(None, DEFAULT, what)
for share in SHARES:
    check(share in listing, "%s listed: %s" % (share, listing))
for share in ("Userdata", "Music", "Picons"):
    check(share not in listing, "no %s share: %s" % (share, listing))
read_and_write("Videos", "/storage/videos", DEFAULT, what)
read_and_write("Configfiles", "/storage/.config", DEFAULT, what)
allowed("Update", DEFAULT, what)

# on the wire: nothing under SMB2; signed, and encrypted when the client can
code, out = smb("Videos", "root", DEFAULT,
                extra=("--option=client min protocol=NT1", "--option=client max protocol=NT1"))
check(code != 0, "SMB1 is refused: %s" % out)
for proto in ("SMB2_02", "SMB2_10", "SMB3_11"):
    allowed("Videos", DEFAULT, "protocol " + proto,
            extra=("--option=client min protocol=" + proto, "--option=client max protocol=" + proto))


def connection_row(extra=()):
    held = subprocess.Popen(["smbclient", "//%s/Videos" % SERVER, "-U", "root", *extra],
                            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, env=dict(os.environ, PASSWD=DEFAULT))
    try:
        for _ in range(50):
            out = run(["smbstatus", "-s", "/run/samba/smb.conf", "-b"]).stdout
            rows = [l for l in out.splitlines() if "SMB" in l and "127.0.0.1" in l]
            if rows:
                return rows[0]
            time.sleep(0.2)
        raise SystemExit("FAIL: no connection in smbstatus: " + out)
    finally:
        held.kill()
        held.wait()


row = connection_row(extra=("--option=client min protocol=SMB3_11",))
print("smbstatus, a client's defaults:", " ".join(row.split()))
check("GMAC" in row or "CMAC" in row, "signed: " + row)
check("GCM" in row or "CCM" in row, "encrypted: " + row)

# nothing of Samba's listens beyond the two SMB ports (the RPC helpers use pipes only)
ports = set()
for name in ("/proc/net/tcp", "/proc/net/tcp6"):
    for line in open(name).read().splitlines()[1:]:
        f = line.split()
        if f[3] == "0A":
            ports.add(int(f[1].rsplit(":", 1)[1], 16))
check(ports == {139, 445}, "listening: %r" % ports)

# ---- whatever LibreELEC's samba.conf or an owner's smb.conf says -----------------------------

with open("/storage/.cache/services/samba.conf") as f:
    opts = f.read()
check('SAMBA_SECURE="false"' in opts, "the .cache options are LibreELEC's default")
write("/storage/.cache/services/samba.conf",
      opts.replace('SAMBA_SECURE="false"', 'SAMBA_SECURE="true"')
      .replace('SAMBA_MINPROTOCOL="SMB2"', 'SAMBA_MINPROTOCOL="SMB1"'))
samba_config()
what = "SAMBA_SECURE=true with libreelec/libreelec, SMB1 asked for"
no_guests(what)
refused(None, "libreelec", "libreelec", what)
refused(None, "root", "libreelec", what)
allowed(None, DEFAULT, what)
check(smb("Videos", "root", DEFAULT, extra=("--option=client min protocol=NT1",
      "--option=client max protocol=NT1"))[0] != 0, what + ": no SMB1")
write("/storage/.cache/services/samba.conf", opts)

OPEN = """# samba.conf v4 (do not remove)
[global]
  map to guest = Bad Password
  guest account = root
  security = user
  passdb backend = smbpasswd
  restrict anonymous = 0
  server min protocol = NT1
  server signing = disabled
  smb encrypt = off
  guest ok = yes

[Open]
  path = /storage/.config
  public = yes
  guest ok = yes
  writeable = yes

[GuestOnly]
  path = /storage/.config
  guest only = yes
  guest ok = yes
  only guest = yes
"""
write("/storage/.config/samba.conf", OPEN)
samba_config()
what = "an owner's samba.conf that opens everything"
check("[Open]" in open("/run/samba/smb.conf").read(), "samba-config took the owner's file")
no_guests(what, ["Open", "GuestOnly"])
allowed("Open", DEFAULT, what)
check(smb("Open", "root", DEFAULT, extra=("--option=client min protocol=NT1",
      "--option=client max protocol=NT1"))[0] != 0, what + ": no SMB1")
row = run(["smbclient", "//%s/Open" % SERVER, "-U", "root", "-c", "ls"],
          env={"PASSWD": DEFAULT}, good=False)
check(row.returncode == 0, what + ": root still reads")

# every share's own refusal: without DFS the client goes straight to the share
run(["busybox", "pkill", "smbd"], good=False)
time.sleep(1)
start_smbd("--option=host msdfs=no")
STRICT = True
no_guests(what + ", each share asked", ["Open", "GuestOnly"])
STRICT = False
run(["busybox", "pkill", "smbd"], good=False)
time.sleep(1)
start_smbd()
os.remove("/storage/.config/samba.conf")

# a USB drive: samba-autoshare runs samba-config again, which shares it for guests
os.makedirs("/media/usbdrive", exist_ok=True)
samba_config()
check("[usbdrive]" in open("/run/samba/smb.conf").read(), "the drive is shared")
no_guests("a USB drive's share", ["usbdrive"])
read_and_write("usbdrive", "/media/usbdrive", DEFAULT, "a USB drive's share")

# ---- the password is one -------------------------------------------------------------------

NEW = "a new pass-phrase 1"
r = tern_ssh("set-password", stdin=NEW + "\n", limited=True)
check(r.stdout == "ok\n" and r.stderr == "", "set-password: %r %r" % (r.stdout, r.stderr))
what = "after set-password"
check(status() == "ssh=off\npassword=changed\nsharing=ready\n", "status: %r" % status())
no_guests(what)
refused(None, "root", DEFAULT, what)
allowed(None, NEW, what)
read_and_write("Configfiles", "/storage/.config", NEW, what)
record = "/storage/.cache/tern-ssh/smbpasswd"
check(os.stat(record).st_mode & 0o777 == 0o600 and os.stat(record).st_uid == 0, "the record is 0600 root's")
check(os.stat(os.path.dirname(record)).st_mode & 0o777 == 0o700, "its folder is root's alone")
found = run(["busybox", "grep", "-r", "-l", "-F", NEW, "/storage", "/run", "/tmp"], good=False)
check(found.stdout == "", "the password is in no file: " + found.stdout)
check(sorted(os.listdir("/run/tern-ssh")) == ["lock", "smbpasswd"], "nothing left in memory: %r"
      % os.listdir("/run/tern-ssh"))

# awkward passwords, each set and then used
for pw in ("  spaces both ends  ", "pässwörd-ünïcode-€", "quo'te \"d\" $x `y` \\ % ; &", "n" * 128):
    r = tern_ssh("set-password", stdin=pw + "\n", limited=True)
    check(r.stdout == "ok\n", "set %r: %r" % (pw[:20], r.stderr))
    allowed("Videos", pw, "password %r" % pw[:20])
    refused("Videos", "root", pw + "x", "password %r and one more" % pw[:20])

# Samba's can't be made: neither changes
tern_ssh("set-password", stdin=NEW + "\n", limited=True)
before = open("/storage/.cache/shadow").read(), open(record).read()
os.rename("/usr/bin/smbpasswd", "/usr/bin/smbpasswd.away")
r = tern_ssh("set-password", stdin="another one 123\n", good=False, limited=True)
check(r.returncode == 1 and "nothing changed" in r.stderr and r.stdout == "", "no smbpasswd: %r" % r.stderr)
check("another one" not in r.stderr, "the password isn't in the error")
os.rename("/usr/bin/smbpasswd.away", "/usr/bin/smbpasswd")
check((open("/storage/.cache/shadow").read(), open(record).read()) == before, "neither changed")
allowed("Videos", NEW, "after the failed change")

# changed by hand (passwd over SSH): tern-samba-login.path runs samba-sync
HAND = "changed by hand 1"
shadow("/storage/.cache/shadow", HAND, "handsalt00000001")
tern_ssh("samba-sync")
what = "a password changed by hand"
check(status() == "ssh=off\npassword=changed\nsharing=password-needed\n", "status: %r" % status())
nobody_logs_in(what, HAND, NEW, DEFAULT)
tern_ssh("set-password", stdin=HAND + "\n", limited=True)
allowed("Videos", HAND, "set once more")

# back to the public default by hand: that one is known
shadow("/storage/.cache/shadow", DEFAULT, "handsalt00000002")
tern_ssh("samba-sync")
allowed("Videos", DEFAULT, "the default again")
refused("Videos", "root", HAND, "the default again")

# a locked or emptied root
for field in ("*", "!" + crypt(DEFAULT, "handsalt00000002"), ""):
    write("/storage/.cache/shadow", "root:%s:::::::\n" % field, 0)
    tern_ssh("samba-sync")
    nobody_logs_in("root's field %r" % field[:4], DEFAULT)

# ---- a box from before this version --------------------------------------------------------

shutil.rmtree("/storage/.cache/tern-ssh")
shadow("/storage/.cache/shadow", NEW, "oldsalt000000001")
tern_ssh("samba-sync")
what = "a password changed before file sharing had one"
check(status() == "ssh=off\npassword=changed\nsharing=password-needed\n", "status: %r" % status())
nobody_logs_in(what, NEW, DEFAULT)
check(not os.path.exists(record), "nothing recorded")

# ---- a private build -----------------------------------------------------------------------

PRIVATE = "the build's own 1"
os.remove("/usr/share/tern-ssh/default-password")
write("/usr/share/tern-ssh/default-nt-hash", nt_hash(PRIVATE), 0o600)
shadow("/usr/cache/shadow", PRIVATE, "imagesalt0000002")
shutil.copyfile("/usr/cache/shadow", "/storage/.cache/shadow")  # a fresh flash
r = tern_ssh("status", good=False, limited=True)
check(r.stdout == "ssh=off\npassword=unknown\nsharing=ready\n", "private status: %r" % r.stdout)
tern_ssh("samba-sync")
allowed("Videos", PRIVATE, "a fresh private build")
refused("Videos", "root", DEFAULT, "a fresh private build")
shadow("/usr/cache/shadow", PRIVATE, "imagesalt0000003")  # an update: a new salt
tern_ssh("samba-sync")
allowed("Videos", PRIVATE, "a private build after an update")
shutil.rmtree("/storage/.cache/tern-ssh")
tern_ssh("samba-sync")
nobody_logs_in("a private box from before this version", PRIVATE, DEFAULT)

run(["busybox", "pkill", "smbd"], good=False)
print("all %d checks passed" % ok)
