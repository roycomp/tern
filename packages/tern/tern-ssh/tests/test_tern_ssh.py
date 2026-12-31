#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests for tern-ssh, in a temporary root with a fake systemctl that records its calls and
a cryptpw that is the host busybox's (mkpasswd, the same code): nothing outside the tree is
touched, nothing is started. The script is run under every shell found of dash, busybox sh
and the host's sh. Self-contained: not installed into the image.

    python3 -I -B packages/tern/tern-ssh/tests/test_tern_ssh.py

Needs `openssl` (a SHA-512 crypt with a chosen salt, for root's hash on the box) and
`busybox` (cryptpw); without either, says so and exits 0 with "skipped". File sharing's
login is tested here with a fake smbd and smbpasswd; e2e/run.sh has the real ones.
Prints "all N checks passed".
"""
import os
import shutil
import stat
import subprocess
import sys
import tempfile

here = os.path.dirname(os.path.abspath(__file__))
script = os.path.join(here, "..", "scripts", "tern-ssh")
nt_tool = os.path.join(here, "..", "scripts", "nt-hash.py")
ok = 0


def check(cond, what):
    global ok
    if not cond:
        raise SystemExit("FAIL: " + str(what))
    ok += 1


busybox = shutil.which("busybox")
openssl = shutil.which("openssl")
if not busybox or not openssl:
    print("skipped: needs busybox and openssl")
    sys.exit(0)

SALT = "abcdefghijklmnop"
OTHER = "Tr1cky pass-phrase!"


def crypt(password, salt=SALT):
    return subprocess.run([openssl, "passwd", "-6", "-salt", salt, "-stdin"],
                          input=password + "\n", capture_output=True, text=True,
                          check=True).stdout.strip()


DEFAULT_HASH = crypt("tern")
check(DEFAULT_HASH.startswith("$6$" + SALT + "$"), "openssl makes a SHA-512 crypt")

shells = []
seen = set()
for cand in (["dash"], [busybox, "sh"], ["sh"]):
    exe = shutil.which(cand[0]) if os.sep not in cand[0] else cand[0]
    if exe and (os.path.realpath(exe), *cand[1:]) not in seen:
        seen.add((os.path.realpath(exe), *cand[1:]))
        shells.append((exe, *cand[1:]))
check(shells, "a shell to run the script")


def shadow_text(root_hash):
    return ("root:%s:::::::\nnobody:*:::::::\n" % root_hash)


class Box:
    """A scratch root: the files the script reads and writes, and the two fakes."""

    def __init__(self, root_hash=DEFAULT_HASH, default_pw="tern", ssh=None, shadow=True):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = os.path.join(self.tmp.name, "root")
        self.bin = os.path.join(self.tmp.name, "bin")
        self.log = os.path.join(self.tmp.name, "calls.log")
        self.services = self.root + "/storage/.cache/services"
        self.shadow = self.root + "/storage/.cache/shadow"
        os.makedirs(self.services)
        os.makedirs(self.root + "/usr/share/services")
        os.makedirs(self.bin)
        with open(self.root + "/usr/share/services/sshd.conf", "w") as f:
            f.write("# sshd options\nSSH_ARGS=\"\"\n")
        if default_pw is not None:
            self.put(self.root + "/usr/share/tern-ssh/default-password", default_pw + "\n")
            os.chmod(self.root + "/usr/share/tern-ssh/default-password", 0o600)
        if ssh == "on":
            self.put(self.services + "/sshd.conf", "SSH_ARGS=\"\"\n")
        elif ssh == "disabled":
            self.put(self.services + "/sshd.disabled", "")
        if shadow:
            self.put(self.shadow, shadow_text(root_hash))
        self.fake("systemctl", 'echo "systemctl $*" >>"%s"\n'
                  '[ -z "$FAKE_SYSTEMCTL_FAIL" ]\n' % self.log)
        self.fake("cryptpw", 'echo "cryptpw $*" >>"%s"\nexec "%s" mkpasswd "$@"\n'
                  % (self.log, busybox))
        # the rest of the tools come from the host's PATH
        self.env = {"PATH": self.bin + ":/usr/bin:/bin", "TERN_SSH_ROOT": self.root}

    def put(self, path, text):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        if os.path.exists(path):
            os.chmod(path, 0o600)  # the shadow file is mode 000 once replaced
        with open(path, "w") as f:
            f.write(text)

    def fake(self, name, body):
        p = os.path.join(self.bin, name)
        with open(p, "w") as f:
            f.write("#!/bin/sh\n" + body)
        os.chmod(p, 0o755)

    def run(self, shell, *args, stdin="", env=None):
        e = dict(self.env)
        e.update(env or {})
        if os.path.exists(self.shadow):
            os.chmod(self.shadow, 0o600)  # the box's root reads mode 000; the test's user can't
        return subprocess.run([*shell, script, *args], input=stdin.encode(),
                              capture_output=True, env=e, timeout=60)

    def calls(self):
        try:
            return open(self.log).read().splitlines()
        except OSError:
            return []

    def shadow_now(self):
        os.chmod(self.shadow, 0o600)
        try:
            return open(self.shadow).read()
        finally:
            os.chmod(self.shadow, 0)

    def everything(self):
        """Every byte under the scratch tree, for 'the password is nowhere'."""
        data = b""
        for dp, _, files in os.walk(self.tmp.name):
            for n in files:
                p = os.path.join(dp, n)
                if os.path.islink(p):
                    continue
                os.chmod(p, 0o600)
                with open(p, "rb") as f:
                    data += f.read()
        return data


def nt_hash(password):
    return subprocess.run([sys.executable, "-I", "-B", nt_tool], input=password + "\n",
                          capture_output=True, text=True, check=True).stdout.strip()


check(nt_hash("password") == "8846F7EAEE8FB117AD06BDD830B7586C", "nt-hash.py")
check(nt_hash("") == "31D6CFE0D16AE931B73C59D7E0C089C0", "nt-hash.py of nothing")


def account(nt, lct="00000001"):
    return "root:0:%s:%s:[U          ]:LCT-%s:" % ("X" * 32, nt, lct)


class Shares(Box):
    """A box whose image has the file server: a fake smbd and smbpasswd, and what the
    build's password leaves in the image."""

    def __init__(self, built="tern", image_salt="IMAGESALT", private=False, **kw):
        if private:
            kw["default_pw"] = None
        super().__init__(**kw)
        self.record = self.root + "/storage/.cache/tern-ssh/smbpasswd"
        self.passdb = self.root + "/run/tern-ssh/smbpasswd"
        self.put(self.root + "/usr/sbin/smbd", "")
        os.chmod(self.root + "/usr/sbin/smbd", 0o755)
        self.put(self.root + "/usr/share/tern-ssh/default-nt-hash", nt_hash(built) + "\n")
        self.put(self.root + "/usr/cache/shadow", shadow_text(crypt(built, image_salt)))
        self.fake("smbpasswd", '''echo "smbpasswd $*" >>"%s"
[ -z "$FAKE_SMBPASSWD_FAIL" ] || exit 1
db=$(sed -n 's/^  passdb backend = smbpasswd://p' "$2")
IFS= read -r a
IFS= read -r b
[ "$a" = "$b" ] || exit 1
printf 'root:0:%%s:%%s:[U          ]:LCT-12345678:\\n' XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX \\
  "$(printf '%%s\\n' "$a" | "%s" -I -B "%s")" >"$db"
''' % (self.log, sys.executable, nt_tool))

    def read(self, path):
        try:
            return open(path).read()
        except OSError:
            return None

    def state(self, shell):
        r = self.run(shell, "status")
        return out(r).splitlines()[-1]

    def root_now(self):
        return self.shadow_now().splitlines()[0].split(":")[1]


def out(r):
    return r.stdout.decode()


def err(r):
    return r.stderr.decode()


for shell in shells:
    name = " ".join(os.path.basename(s) for s in shell)

    def t(what):
        return "%s: %s" % (name, what)

    # --- status: ssh on/off, default or changed
    for ssh, want in ((None, "off"), ("on", "on"), ("disabled", "off")):
        b = Box(ssh=ssh)
        r = b.run(shell, "status")
        check(r.returncode == 0, t("status exits 0 (%s)" % ssh))
        check(out(r) == "ssh=%s\npassword=default\n" % want, t("status %s: %r" % (ssh, out(r))))
        check(err(r) == "", t("status is silent on stderr"))
        check(b.calls() == ["cryptpw -m sha512 -S " + SALT], t("status runs only cryptpw: %r" % b.calls()))

    b = Box(root_hash=crypt(OTHER))
    r = b.run(shell, "status")
    check(out(r) == "ssh=off\npassword=changed\n" and r.returncode == 0, t("changed password"))
    check(OTHER.encode() not in r.stdout + r.stderr, t("status never prints a password"))

    # a box updated to an image hashed with another salt: root's own salt decides, so a box
    # still on the default stays default (the image has no hash to compare, only the text)
    for salt in ("ZZZZZZZZZZZZZZZZ", "a", "x.Y/9"):
        b = Box(root_hash=crypt("tern", salt))
        r = b.run(shell, "status")
        check(r.returncode == 0 and out(r) == "ssh=off\npassword=default\n", t("salt %s" % salt))
        check(b.calls() == ["cryptpw -m sha512 -S %s" % salt], t("cryptpw argv: %r" % b.calls()))
    # a changed password stays changed whatever its salt
    b = Box(root_hash=crypt(OTHER, "ZZZZZZZZZZZZZZZZ"))
    check(out(b.run(shell, "status")).endswith("password=changed\n"), t("changed, other salt"))
    # other methods the box could have: sha256 and md5 of the default
    for flag, method in (("-5", "sha256"), ("-1", "md5")):
        h = subprocess.run([openssl, "passwd", flag, "-salt", "abcdefgh", "-stdin"],
                           input="tern\n", capture_output=True, text=True).stdout.strip()
        b = Box(root_hash=h)
        check(out(b.run(shell, "status")).endswith("password=default\n"), t("method %s" % method))
    # odd fields are changed, never default and never an error
    for odd in ("*", "!", "", "x", "$1$abc$xyz", "$6$rounds=5000$salt$abc", "$6$$abc", "$6$noend",
                "$6$salt$", "$6$sa lt$abc", "$9$salt$abc", "$6$abc$def$ghi"):
        b = Box(root_hash=odd)
        r = b.run(shell, "status")
        check(r.returncode == 0 and out(r).endswith("password=changed\n"), t("odd hash %r" % odd))

    # a build with a private ROOT_PASSWORD installs no default-password file: unknown
    b = Box(default_pw=None)
    r = b.run(shell, "status")
    check(r.returncode == 1 and out(r) == "ssh=off\npassword=unknown\n", t("no default file"))
    check(b.calls() == [] and err(r) == "", t("unknown runs nothing"))
    # the default's text is never in the arguments, the output or any file the script writes
    b = Box(root_hash=crypt("tern", "QQQQQQQQ"), default_pw="needle-default-1")
    b.fake("cryptpw", 'echo "argv:$*" >>"%s"\ncat >"%s/stdin"\nexec "%s" mkpasswd "$@" </"%s/stdin"\n'
           % (b.log, b.tmp.name, busybox, b.tmp.name))
    r = b.run(shell, "status")
    check(open(b.tmp.name + "/stdin").read() == "needle-default-1\n", t("default on stdin"))
    check(b.calls() == ["argv:-m sha512 -S QQQQQQQQ"], t("not in argv: %r" % b.calls()))
    check(b"needle-default-1" not in r.stdout + r.stderr, t("not in the output"))
    check(out(r).endswith("password=changed\n"), t("another text is changed"))

    # no shadow, or no root line
    b = Box(shadow=False)
    r = b.run(shell, "status")
    check(r.returncode == 1 and out(r) == "ssh=off\npassword=unknown\n", t("no shadow file"))
    b = Box()
    b.put(b.shadow, "nobody:*:::::::\n")
    r = b.run(shell, "status")
    check(r.returncode == 1 and out(r).endswith("password=unknown\n"), t("no root line"))

    # --- enable
    for before in (None, "disabled", "on"):
        b = Box(ssh=before)
        r = b.run(shell, "enable")
        check(r.returncode == 0 and out(r) == "ok\n", t("enable from %s" % before))
        check(os.path.isfile(b.services + "/sshd.conf"), t("sshd.conf is there"))
        check(open(b.services + "/sshd.conf").read() == "# sshd options\nSSH_ARGS=\"\"\n",
              t("sshd.conf is the image's"))
        check(not os.path.exists(b.services + "/sshd.disabled"), t("sshd.disabled is gone"))
        check(os.listdir(b.services) == ["sshd.conf"], t("no temporary file left"))
        check(b.calls() == ["systemctl start sshd.service"], t("sshd started: %r" % b.calls()))
        check(out(b.run(shell, "status")).startswith("ssh=on\n"), t("status after enable"))

    b = Box()
    os.remove(b.root + "/usr/share/services/sshd.conf")
    r = b.run(shell, "enable")
    check(r.returncode == 1 and "missing" in err(r) and out(r) == "", t("enable without the image's file"))
    b = Box()
    r = b.run(shell, "enable", env={"FAKE_SYSTEMCTL_FAIL": "1"})
    check(r.returncode == 1 and out(r) == "" and "did not start" in err(r), t("enable: start fails"))

    # --- disable
    for before in ("on", None, "disabled"):
        b = Box(ssh=before)
        r = b.run(shell, "disable")
        check(r.returncode == 0 and out(r) == "ok\n", t("disable from %s" % before))
        check(os.listdir(b.services) == ["sshd.disabled"], t("only sshd.disabled: %r" % os.listdir(b.services)))
        check(b.calls() == ["systemctl stop sshd.service"], t("sshd stopped"))
        check(out(b.run(shell, "status")).startswith("ssh=off\n"), t("status after disable"))
        # tern-sshd-defaults.service runs only when neither file is there
        check(os.path.exists(b.services + "/sshd.disabled"), t("the defaults service stays off"))
    b = Box(ssh="on")
    r = b.run(shell, "disable", env={"FAKE_SYSTEMCTL_FAIL": "1"})
    check(r.returncode == 1 and os.path.exists(b.services + "/sshd.disabled"),
          t("disable: the choice is written even if the stop fails"))
    # enable then disable then enable
    b = Box()
    for c in ("enable", "disable", "enable"):
        check(b.run(shell, c).returncode == 0, t(c))
    check(os.listdir(b.services) == ["sshd.conf"], t("round trip"))

    # --- set-password
    for pw in (OTHER, "12345678", "a" * 128, "pässwörd-ünïcode", "with 'quotes' and $dollar `tick` \\ \"q\" ; & | <>"):
        for tail in ("\n", ""):
            b = Box()
            r = b.run(shell, "set-password", stdin=pw + tail)
            check(r.returncode == 0 and out(r) == "ok\n" and err(r) == "", t("set %r" % pw[:12]))
            shadow = b.shadow_now()
            lines = shadow.splitlines()
            check(len(lines) == 2 and lines[1] == "nobody:*:::::::", t("other lines kept"))
            check(lines[0].startswith("root:$6$") and lines[0].endswith(":::::::"), t("root line: %s" % lines[0][:12]))
            h = lines[0].split(":")[1]
            check(h != DEFAULT_HASH and h.split("$")[2] != SALT, t("a fresh salt"))
            check(stat.S_IMODE(os.stat(b.shadow).st_mode) == 0, t("shadow is mode 000"))
            check(not os.path.exists(b.shadow + ".tern-new"), t("no temporary shadow"))
            check(crypt(pw, h.split("$")[2]) == h, t("the hash is the password's"))
            check(out(b.run(shell, "status")).endswith("password=changed\n"), t("status: changed"))
            # never in a command line, an output, a file other than as its hash
            check(all(pw not in c for c in b.calls()), t("password not in any fake's argv"))
            check(pw.encode() not in r.stdout + r.stderr + b.everything(), t("password nowhere"))

    # the default's text is judged by text, not by salt (set-password refuses 'tern': too short)
    b = Box(root_hash=crypt(OTHER))
    check(b.run(shell, "set-password", stdin="tern\n").returncode == 3, t("'tern' is too short to set"))
    b = Box(root_hash=crypt(OTHER), default_pw="default-pass")
    check(b.run(shell, "set-password", stdin="default-pass\n").returncode == 0, t("set it again"))
    check(out(b.run(shell, "status")).endswith("password=default\n"), t("the same text is default"))

    # refusals: nothing changes, exit 3, a reason on stderr
    refused = (
        ("", "too-short"), ("\n", "too-short"), ("1234567\n", "too-short"),
        ("a" * 129 + "\n", "too-long"), ("a" * 4000 + "\n", "too-long"),
        ("abcd\tefgh\n", "bad-character"), ("abcdefgh\r\n", "bad-character"),
        ("abcdefgh\x1b[0m\n", "bad-character"), ("abcdefgh\x7f\n", "bad-character"),
        ("abcdefgh\nijklmnop\n", "bad-character"), ("abcdefgh\n\n", "bad-character"),
        ("abcdefgh\n\n\n", "bad-character"), ("\nabcdefgh\n", "bad-character"),
    )
    for stdin, why in refused:
        b = Box()
        before = b.shadow_now()
        r = b.run(shell, "set-password", stdin=stdin)
        check(r.returncode == 3 and out(r) == "", t("refused %r: rc=%d" % (stdin[:12], r.returncode)))
        check(err(r) == "tern-ssh: refused: %s\n" % why, t("reason for %r: %r" % (stdin[:12], err(r))))
        check(b.shadow_now() == before and b.calls() == [], t("refused: nothing touched"))
        if len(stdin) > 6:
            check(stdin.strip() not in err(r), t("refusal does not echo the password"))

    # a shadow without root, no shadow
    b = Box()
    b.put(b.shadow, "nobody:*:::::::\n")
    r = b.run(shell, "set-password", stdin="long-enough-1\n")
    check(r.returncode == 1 and "no root entry" in err(r) and "long-enough-1" not in err(r), t("no root line"))
    check(b.shadow_now() == "nobody:*:::::::\n" and not os.path.exists(b.shadow + ".tern-new"),
          t("shadow left alone"))
    b = Box(shadow=False)
    check(b.run(shell, "set-password", stdin="long-enough-1\n").returncode == 1, t("no shadow file"))
    # a hashing tool that fails: nothing written
    b = Box()
    b.fake("cryptpw", "exit 1\n")
    before = b.shadow_now()
    r = b.run(shell, "set-password", stdin="long-enough-1\n")
    check(r.returncode == 1 and b.shadow_now() == before, t("cryptpw failing changes nothing"))
    b.fake("cryptpw", "echo 'bad:hash'\n")
    r = b.run(shell, "set-password", stdin="long-enough-1\n")
    check(r.returncode == 1 and b.shadow_now() == before, t("a strange hash is not written"))

    # the password reaches cryptpw on stdin and nowhere else
    b = Box()
    b.fake("cryptpw", 'echo "argv:$*" >>"%s"\ncat >"%s/stdin"\n'
           'echo \'$6$salt$abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789./\'\n'
           % (b.log, b.tmp.name))
    r = b.run(shell, "set-password", stdin="needle-needle-1\n")
    check(r.returncode == 0, t("fake hashing tool"))
    check(open(b.tmp.name + "/stdin").read() == "needle-needle-1\n", t("cryptpw gets it on stdin"))
    check(b.calls() == ["argv:-m sha512"], t("and not in its arguments: %r" % b.calls()))
    check("needle" not in b.shadow_now(), t("the shadow file has the hash only"))

    # --- file sharing's login (ADR-0025)
    # an image without the server: no line, nothing written
    b = Box()
    r = b.run(shell, "samba-sync")
    check(r.returncode == 0 and out(r) == "" and not os.path.exists(b.root + "/run/tern-ssh"),
          t("no smbd: samba-sync does nothing"))
    r = b.run(shell, "set-password", stdin=OTHER + "\n")
    check(r.returncode == 0 and not os.path.exists(b.root + "/storage/.cache/tern-ssh"),
          t("no smbd: no sharing password"))

    # the default: the image's NT hash, recorded beside root's hash
    b = Shares()
    check(out(b.run(shell, "status")) == "ssh=off\npassword=default\nsharing=ready\n", t("default ready"))
    check(b.read(b.record) is None and b.read(b.passdb) is None, t("status writes nothing"))
    r = b.run(shell, "samba-sync")
    check(r.returncode == 0 and out(r) == "" and err(r) == "", t("sync: %r" % err(r)))
    check(b.read(b.passdb) == account(nt_hash("tern")) + "\n", t("passdb: %r" % b.read(b.passdb)))
    check(b.read(b.record) == "# root:%s\n%s\n" % (DEFAULT_HASH, account(nt_hash("tern"))), t("record"))
    check(stat.S_IMODE(os.stat(b.record).st_mode) == 0o600, t("record 0600"))
    check(stat.S_IMODE(os.stat(os.path.dirname(b.record)).st_mode) == 0o700, t("its folder 0700"))
    check(stat.S_IMODE(os.stat(b.passdb).st_mode) == 0o600, t("passdb 0600"))
    before = os.stat(b.record).st_mtime_ns
    b.run(shell, "samba-sync")
    check(os.stat(b.record).st_mtime_ns == before, t("the record is written only when it changes"))
    check(all("smbpasswd" not in c for c in b.calls()), t("sync needs no smbpasswd"))

    # set-password sets both
    b = Shares()
    r = b.run(shell, "set-password", stdin=OTHER + "\n")
    check(r.returncode == 0 and out(r) == "ok\n" and err(r) == "", t("set both: %r" % err(r)))
    made = account(nt_hash(OTHER), "12345678")
    check(b.read(b.record) == "# root:%s\n%s\n" % (b.root_now(), made), t("record beside the new hash"))
    check(b.read(b.passdb) == made + "\n", t("passdb has the new one"))
    check(b.state(shell) == "sharing=ready", t("ready"))
    check(all(OTHER not in c for c in b.calls()), t("not in any argv: %r" % b.calls()))
    check(OTHER.encode() not in r.stdout + r.stderr + b.everything(), t("in no file"))
    check(not os.path.exists(b.root + "/run/tern-ssh/new"), t("the work folder is gone"))

    # smbpasswd fails, or the record can't be kept: neither changes
    for how in ("tool", "record"):
        b = Shares()
        b.run(shell, "samba-sync")
        if how == "record":
            os.remove(b.record)
            os.rmdir(os.path.dirname(b.record))
            b.put(os.path.dirname(b.record), "in the way")
        shadow_before, record_before = b.shadow_now(), b.read(b.record)
        r = b.run(shell, "set-password", stdin=OTHER + "\n",
                  env={"FAKE_SMBPASSWD_FAIL": "1"} if how == "tool" else {})
        check(r.returncode == 1 and out(r) == "" and "nothing changed" in err(r), t("%s: %r" % (how, err(r))))
        check(OTHER not in err(r), t("the password isn't in the error"))
        check(b.shadow_now() == shadow_before and b.read(b.record) == record_before, t(how + ": unchanged"))
        check(not os.path.exists(b.shadow + ".tern-new"), t("no temporary shadow"))
    # a refused password touches neither
    b = Shares()
    check(b.run(shell, "set-password", stdin="short\n").returncode == 3, t("refused"))
    check(b.calls() == [] and b.read(b.record) is None, t("refused: no smbpasswd"))

    # changed by hand, or before file sharing had a password: nobody, never the default
    for field in (crypt(OTHER), "*", "!" + DEFAULT_HASH, ""):
        b = Shares(root_hash=field)
        b.run(shell, "samba-sync")
        check(b.read(b.passdb) == "\n", t("closed for %r" % field[:4]))
        check(b.state(shell) == "sharing=password-needed", t("password-needed for %r" % field[:4]))
        check(b.read(b.record) is None, t("nothing recorded"))
    b = Shares()
    b.run(shell, "set-password", stdin=OTHER + "\n")
    b.put(b.shadow, shadow_text(crypt("changed by hand", "HANDSALT")))
    b.run(shell, "samba-sync")
    check(b.read(b.passdb) == "\n" and b.state(shell) == "sharing=password-needed", t("changed by hand"))

    # a private build: a fresh flash has the image's hash; an update re-salts the image's
    b = Shares(built="private one", private=True, root_hash=crypt("private one", "IMAGESALT"))
    b.run(shell, "samba-sync")
    check(b.read(b.passdb) == account(nt_hash("private one")) + "\n", t("private fresh flash"))
    b.put(b.root + "/usr/cache/shadow", shadow_text(crypt("private one", "NEWSALT")))
    b.run(shell, "samba-sync")
    check(b.read(b.passdb) == account(nt_hash("private one")) + "\n", t("private, after an update"))
    r = b.run(shell, "status")
    check(out(r) == "ssh=off\npassword=unknown\nsharing=ready\n" and r.returncode == 1, t("private status"))
    b = Shares(built="private one", private=True, root_hash=crypt("private one", "OLDSALT"))
    b.run(shell, "samba-sync")
    check(b.read(b.passdb) == "\n", t("a private box from before: closed"))

    # a passdb that can't be written: none is left
    b = Shares()
    b.run(shell, "samba-sync")
    os.makedirs(b.passdb + ".tern-new/x")
    r = b.run(shell, "samba-sync")
    check(r.returncode == 1 and not os.path.exists(b.passdb), t("fails closed"))

    # --- usage
    b = Box()
    for args in ((), ("bogus",), ("status", "extra"), ("set-password", "pw12345678"), ("enable", "-x")):
        r = b.run(shell, *args)
        check(r.returncode == 2 and out(r) == "" and "usage" in err(r), t("usage %r" % (args,)))
    check(b.calls() == [] and os.listdir(b.services) == [], t("usage changes nothing"))

# on the box the paths are fixed: the environment's root is the only way out, and a
# non-test run keeps the system PATH
src = open(script).read()
check("PATH=/usr/sbin:/usr/bin:/sbin:/bin" in src, "the box's PATH is fixed")
check("set -x" not in src and "xtrace" not in src, "no tracing")

print("all %d checks passed" % ok)
