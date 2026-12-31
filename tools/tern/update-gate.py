#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""The pre-install gate for a Tern update (docs/decisions/0019-update-gate.md).

An update that doesn't boot, or boots without SSH, is undone only by a fresh flash (the
initramfs keeps no copy of the old system), so `tools/tern/pi.sh update` runs this first
and copies nothing unless every check passes.

  update-gate.py check <update.tar> [options]
      --reference DIR       the running system's reference (see make-reference): what the
                            new image is diffed against (removed files, changed modes,
                            users, distribution/arch/project)
      --box-info FILE       key=value facts read from the box (pi.sh collects them):
                            kernel_md5, system_md5, update_dir, storage_free_kb
      --allow-removed GLOB  a path (relative to /) that may be gone from the new image;
                            tools/tern/update-gate.allow is read as well
      --save-candidate DIR  keep the new image's reference there (pi.sh records it as
                            known-good once the box has booted it)
  update-gate.py make-reference <SYSTEM> <DIR>
      write the reference of a SYSTEM squashfs: its listing, the file ids, os-release,
      passwd and group

Exit status: 0 every check passed; 1 refused (a check failed; --force may override, typed
at pi.sh); 2 refused for good (damaged package, unreadable squashfs: nothing to override);
64 usage.

Needs unsquashfs (squashfs-tools). Python 3, standard library only; run it with -I -B.
"""

import argparse
import fnmatch
import gzip
import hashlib
import os
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ALLOW_FILE = os.path.join(HERE, "update-gate.allow")

# Files that are meant to be readable by their owner alone. Anything else without
# "other" read (a umask 077 build leaves most of the image that way) is refused.
PRIVATE_FILES = {
    "usr/cache/shadow": {0o000, 0o600},  # root's hash; seeded into /storage/.cache at first boot
    "usr/share/tern-shell/keys.conf": {0o600},  # a personal image's library keys
    "usr/share/tern-ssh/default-password": {0o600},  # Tern's public default password
    "usr/share/tern-ssh/default-nt-hash": {0o600},  # the build's password, for file sharing
}
# Set-id files that are meant to be: path -> mode
SETID_FILES = {
    "usr/bin/busybox": 0o4755,
    "usr/lib/dbus/dbus-daemon-launch-helper": 0o4750,  # root:dbus
}

# A path (or its parent chain) removed from here between two images is refused unless
# allowed (update-gate.allow / --allow-removed): what SSH, the network, systemd and the
# boot are made of.
PROTECTED_PREFIXES = (
    "etc",
    "usr/sbin",
    "usr/bin",
    "usr/lib/systemd",
    "usr/lib/openssh",
    "usr/lib/connman",
    "usr/lib/dbus",
    "usr/lib/udev",
    "usr/lib/tmpfiles.d",
    "usr/lib/sysctl.d",
    "usr/share/dbus-1",
    "usr/share/services",
    "usr/cache",
    "usr/config",
    "usr/share/tern-shell",
    "usr/share/tern-ssh",
)

# What an image needs for SSH, the network and the boot to come up: (path, kind)
# kind: x executable file, f file, d directory, l symlink that resolves inside the image
REQUIRED = [
    # systemd and the boot
    ("usr/lib/systemd/systemd", "x"),
    ("usr/sbin/init", "l"),
    ("usr/bin/systemctl", "x"),
    ("usr/lib/systemd/systemd-journald", "x"),
    ("usr/lib/systemd/systemd-udevd", "x"),
    ("usr/lib/systemd/systemd-logind", "x"),
    ("usr/lib/systemd/system/default.target", "l"),
    ("usr/lib/systemd/system/tern.target", "f"),
    ("usr/lib/systemd/system/multi-user.target", "f"),
    ("usr/lib/systemd/system/sysinit.target", "f"),
    ("usr/lib/systemd/system/basic.target", "f"),
    ("usr/lib/systemd/system/local-fs.target", "f"),
    ("usr/lib/systemd/system/storage.mount.d", "d"),
    ("usr/lib/systemd/system/flash.mount.d", "d"),
    ("usr/lib/systemd/system/sysinit.target.wants/systemd-journald.service", "l"),
    ("usr/lib/systemd/system/tern-shell.service", "f"),
    ("usr/lib/systemd/system/tern.target.wants/tern-shell.service", "l"),
    ("usr/bin/tern-shell", "x"),
    ("usr/bin/busybox", "x"),
    ("bin", "l"),
    ("usr/bin/sh", "l"),
    ("etc/os-release", "f"),
    ("etc/fstab", "f"),
    ("etc/machine-id", "l"),
    ("etc/passwd", "f"),
    ("etc/group", "f"),
    ("etc/nsswitch.conf", "f"),
    ("etc/systemd/journald.conf", "f"),
    ("usr/lib/libnss_files.so.2", "x"),
    # SSH
    ("usr/sbin/sshd", "x"),
    ("usr/bin/ssh-keygen", "x"),
    ("usr/lib/openssh/sshd-session", "x"),
    ("usr/lib/openssh/sshd-auth", "x"),
    ("usr/lib/openssh/sftp-server", "x"),
    ("etc/ssh/sshd_config", "f"),
    ("usr/lib/systemd/system/sshd.service", "f"),
    ("usr/lib/systemd/system/tern-sshd-defaults.service", "f"),
    ("usr/lib/systemd/system/multi-user.target.wants/sshd.service", "l"),
    ("usr/lib/systemd/system/multi-user.target.wants/tern-sshd-defaults.service", "l"),
    ("usr/share/services/sshd.conf", "f"),
    ("usr/lib/tmpfiles.d/z_04_openssh.conf", "f"),
    ("usr/bin/tern-ssh", "x"),
    ("usr/cache/shadow", "f"),
    ("etc/shadow", "l"),
    # network: connman over dbus
    ("usr/sbin/connmand", "x"),
    ("usr/bin/connmanctl", "x"),
    ("usr/lib/connman/connman-setup", "x"),
    ("etc/connman/main.conf", "f"),
    ("usr/lib/systemd/system/connman.service", "f"),
    ("usr/lib/systemd/system/multi-user.target.wants/connman.service", "l"),
    ("usr/lib/systemd/system/network-base.service", "f"),
    ("usr/lib/systemd/system/network.target.wants/network-base.service", "l"),
    ("usr/bin/dbus-daemon", "x"),
    ("usr/lib/dbus/dbus-daemon-launch-helper", "f"),
    ("etc/dbus-1/system.conf", "f"),
    ("usr/lib/systemd/system/dbus.service", "f"),
    ("usr/lib/systemd/system/dbus.socket", "f"),
    ("usr/lib/systemd/system/multi-user.target.wants/dbus.service", "l"),
    ("usr/lib/systemd/system/sockets.target.wants/dbus.socket", "l"),
    ("usr/lib/systemd/system/tern.target.wants/tern-network-wait.service", "l"),
    # time
    ("usr/lib/systemd/systemd-timesyncd", "x"),
]

# Programs whose shared libraries (all of them, transitively) must be in the image, and
# built for aarch64
ELF_ROOTS = [
    "usr/lib/systemd/systemd",
    "usr/lib/systemd/systemd-journald",
    "usr/lib/systemd/systemd-udevd",
    "usr/bin/systemctl",
    "usr/sbin/sshd",
    "usr/lib/openssh/sshd-session",
    "usr/lib/openssh/sshd-auth",
    "usr/bin/ssh-keygen",
    "usr/sbin/connmand",
    "usr/bin/dbus-daemon",
    "usr/bin/tern-shell",
]

# Units whose ExecStart (and ExecStartPre) programs must exist in the image
CRITICAL_UNITS = [
    "sshd.service",
    "tern-sshd-defaults.service",
    "connman.service",
    "dbus.service",
    "network-base.service",
    "tern-shell.service",
    "tern-network-wait.service",
    "systemd-journald.service",
]

# The initramfs inside KERNEL: what its /init (LibreELEC's script) runs
INITRAMFS_REQUIRED = [
    ("init", "x"),
    ("functions", "f"),
    ("dev/console", "c"),
    ("usr/bin/busybox", "x"),
    ("usr/bin/sh", "l"),
    ("usr/lib/ld.so", "f"),
    ("usr/lib/libc.so", "f"),
    ("usr/sbin/e2fsck", "x"),
    ("usr/sbin/fsck.fat", "x"),
]

SQUASHFS_COMPRESSIONS = {"gzip", "lz4", "lzo", "xz", "zstd"}  # the kernel's CONFIG_SQUASHFS_*

LISTING = re.compile(
    r"^([-dlcbps])([-rwxsStT]{9}) (\S+)/(\S+)\s+(\d+(?:,\s*\d+)?)\s+"
    r"(\d{4}-\d\d-\d\d \d\d:\d\d(?::\d\d)?) (.*)$"
)


class Entry:
    __slots__ = ("path", "kind", "mode", "owner", "group", "size", "target")

    def __init__(self, path, kind, mode, owner, group, size, target):
        self.path = path
        self.kind = kind
        self.mode = mode
        self.owner = owner
        self.group = group
        self.size = size
        self.target = target

    def ident(self):
        return (self.kind, self.mode, self.owner, self.group)


def parse_mode(text):
    mode = 0
    for i, ch in enumerate(text):
        bit = 1 << (8 - i)
        if ch in "rwx":
            mode |= bit
        elif ch in "sS" and i in (2, 5):
            mode |= 0o4000 if i == 2 else 0o2000
            if ch == "s":
                mode |= bit
        elif ch in "tT" and i == 8:
            mode |= 0o1000
            if ch == "t":
                mode |= bit
    return mode


def parse_listing(text):
    """`unsquashfs -lls` output to {path: Entry}; the root is ''."""
    entries = {}
    for line in text.splitlines():
        m = LISTING.match(line)
        if not m:
            continue
        kind, perm, owner, group, size, _when, name = m.groups()
        target = None
        if kind == "l" and " -> " in name:
            name, target = name.split(" -> ", 1)
        if name == "squashfs-root":
            name = ""
        elif name.startswith("squashfs-root/"):
            name = name[len("squashfs-root/"):]
        entries[name] = Entry(name, kind, parse_mode(perm), owner, group, size, target)
    return entries


def resolve(entries, path, _depth=0):
    """Follow symlinks in an image listing. Returns the Entry, None (missing), or the string
    "external" for a link that leaves the image (into /storage, /run, ...)."""
    if _depth > 40:
        return None
    parts = [p for p in path.split("/") if p]
    cur = []
    i = 0
    while i < len(parts):
        part = parts[i]
        if part == ".":
            i += 1
            continue
        if part == "..":
            if cur:
                cur.pop()
            i += 1
            continue
        cand = "/".join(cur + [part])
        e = entries.get(cand)
        if e is None:
            return None
        if e.kind == "l":
            tgt = e.target or ""
            if tgt.startswith("/"):
                top = tgt.lstrip("/").split("/", 1)[0]
                if top in ("storage", "run", "proc", "sys", "dev", "tmp", "flash", "var"):
                    return "external"
                rest = [p for p in tgt.split("/") if p]
                new = rest + parts[i + 1:]
            else:
                rest = [p for p in tgt.split("/") if p]
                new = cur + rest + parts[i + 1:]
            return resolve(entries, "/".join(new), _depth + 1)
        cur.append(part)
        i += 1
    return entries.get("/".join(cur)) if cur else entries.get("")


def read_text(path):
    try:
        with open(path, "r", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def modestr(mode):
    return "%04o" % mode


class Report:
    def __init__(self):
        self.rows = []  # (status, hard, group, text)

    def passed(self, group, text):
        self.rows.append(("PASS", False, group, text))

    def fail(self, group, text, hard=False):
        self.rows.append(("FAIL", hard, group, text))

    def warn(self, group, text):
        self.rows.append(("WARN", False, group, text))

    @property
    def failed(self):
        return any(r[0] == "FAIL" for r in self.rows)

    @property
    def hard(self):
        return any(r[0] == "FAIL" and r[1] for r in self.rows)

    def status(self):
        return 2 if self.hard else (1 if self.failed else 0)

    def show(self, out=sys.stdout):
        for status, hard, group, text in self.rows:
            tag = status + ("!" if hard else "")
            first, *rest = text.split("\n")
            print("  %-5s %-12s %s" % (tag, group, first), file=out)
            for r in rest:
                print("  %-5s %-12s   %s" % ("", "", r), file=out)
        n_pass = sum(1 for r in self.rows if r[0] == "PASS")
        n_fail = sum(1 for r in self.rows if r[0] == "FAIL")
        n_warn = sum(1 for r in self.rows if r[0] == "WARN")
        verdict = (
            "REFUSED for good (nothing to override)"
            if self.hard
            else ("REFUSED" if self.failed else "OK")
        )
        print("gate: %s: %d passed, %d failed, %d warnings" % (verdict, n_pass, n_fail, n_warn), file=out)


def md5_of(path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def run_unsquashfs(args, timeout=600):
    try:
        p = subprocess.run(
            ["unsquashfs"] + args, capture_output=True, text=True, errors="replace", timeout=timeout
        )
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, "", str(e)
    return p.returncode, p.stdout, p.stderr


# ---- the package: tar, checksums ---------------------------------------------------------


def safe_member(m):
    n = m.name
    if n.startswith("/") or ".." in n.split("/"):
        return False
    return m.isreg() or m.isdir()


def check_package(rep, tar_path, work):
    """Returns (system_path, kernel_path, release) or None after a refusal."""
    g = "package"
    sidecar = tar_path + ".sha256"
    got = sha256_of(tar_path)
    if not os.path.isfile(sidecar):
        rep.fail(g, "no %s next to the tar (make image writes it)" % os.path.basename(sidecar), hard=True)
    else:
        words = (read_text(sidecar) or "").split()
        want = words[0].lower() if words else ""
        if want != got:
            rep.fail(g, "sha256 of the tar is %s, its .sha256 file says %s" % (got, want or "nothing"), hard=True)
        else:
            rep.passed(g, "tar sha256 matches %s" % os.path.basename(sidecar))

    try:
        tf = tarfile.open(tar_path, "r:")
    except (tarfile.TarError, OSError) as e:
        rep.fail(g, "the tar can't be read: %s" % e, hard=True)
        return None
    with tf:
        members = {}
        try:
            for m in tf:
                if not safe_member(m):
                    rep.fail(g, "tar member %r is not a plain file or directory inside the archive" % m.name, hard=True)
                    return None
                members[m.name.rstrip("/")] = m
        except (tarfile.TarError, OSError, EOFError) as e:
            rep.fail(g, "the tar is damaged: %s" % e, hard=True)
            return None
        tops = {n.split("/", 1)[0] for n in members}
        if len(tops) != 1:
            rep.fail(g, "the tar must hold one top directory, found %d" % len(tops), hard=True)
            return None
        top = tops.pop()
        need = ["target/KERNEL", "target/SYSTEM", "target/KERNEL.md5", "target/SYSTEM.md5", "RELEASE", "update.sh"]
        missing = [n for n in need if "%s/%s" % (top, n) not in members]
        if missing:
            rep.fail(g, "missing from the tar: " + ", ".join(missing), hard=True)
            return None
        paths = {}
        for n in ("KERNEL", "SYSTEM", "KERNEL.md5", "SYSTEM.md5", "RELEASE"):
            dest = os.path.join(work, n)
            src = tf.extractfile(members["%s/%s" % (top, "target/" + n if n != "RELEASE" else n)])
            with open(dest, "wb") as out:
                shutil.copyfileobj(src, out, 1 << 20)
            paths[n] = dest
    ok = True
    for n in ("KERNEL", "SYSTEM"):
        words = (read_text(paths[n + ".md5"]) or "").split()
        want = words[0].lower() if words else ""
        name = words[1] if len(words) > 1 else ""
        have = md5_of(paths[n])
        if want != have:
            rep.fail(g, "%s md5 is %s, target/%s.md5 says %s" % (n, have, n, want or "nothing"), hard=True)
            ok = False
        elif name != "target/" + n:
            # the initramfs rewrites "target/<name>" in this file before md5sum -c
            rep.fail(g, "target/%s.md5 names %r, the initramfs expects 'target/%s'" % (n, name, n), hard=True)
            ok = False
    if not ok:
        return None
    rep.passed(g, "KERNEL and SYSTEM md5 match their .md5 files")
    release = (read_text(paths["RELEASE"]) or "").strip()
    return paths["SYSTEM"], paths["KERNEL"], release


# ---- SYSTEM -------------------------------------------------------------------------------


def read_system(rep, system):
    g = "squashfs"
    rc, out, err = run_unsquashfs(["-s", system])
    if rc != 0:
        rep.fail(g, "unsquashfs -s failed: %s" % err.strip()[:200], hard=True)
        return None
    comp = re.search(r"^Compression (\S+)", out, re.M)
    comp = comp.group(1) if comp else "?"
    if comp not in SQUASHFS_COMPRESSIONS:
        rep.fail(g, "SYSTEM is compressed with %s, which the kernel can't mount" % comp, hard=True)
        return None
    rc, out, err = run_unsquashfs(["-lls", system])
    entries = parse_listing(out)
    if rc != 0 or len(entries) < 1000 or "bin" not in entries:
        rep.fail(
            g,
            "SYSTEM's file list can't be read (%d entries, status %d): %s" % (len(entries), rc, err.strip()[:200]),
            hard=True,
        )
        return None
    rep.passed(g, "SYSTEM is a readable squashfs (%s): %d entries" % (comp, len(entries)))
    return entries, out


def extract_files(system, dest, names):
    """Extract some files of SYSTEM into dest, as the current user (modes may differ)."""
    if not names:
        return
    run_unsquashfs(["-q", "-no-xattrs", "-f", "-d", dest, system] + sorted(names))


def check_permissions(rep, entries):
    g = "permissions"
    problems = []
    for path, e in sorted(entries.items()):
        if e.kind == "l":
            continue
        shown = path or "/"
        other = e.mode & 0o007
        if path in PRIVATE_FILES:
            if e.mode & 0o7777 not in PRIVATE_FILES[path]:
                problems.append("%s is %s, expected one of %s" % (shown, modestr(e.mode), "/".join(modestr(m) for m in sorted(PRIVATE_FILES[path]))))
            continue
        if path in SETID_FILES:
            if e.mode & 0o7777 != SETID_FILES[path]:
                problems.append("%s is %s, expected %s" % (shown, modestr(e.mode), modestr(SETID_FILES[path])))
            continue
        if e.mode & 0o6000:
            problems.append("%s is set-id (%s) and not on the list" % (shown, modestr(e.mode)))
            continue
        if e.kind == "d":
            if other & 0o5 != 0o5:
                problems.append("directory %s is %s (others can't enter it)" % (shown, modestr(e.mode)))
        elif e.kind == "-":
            if not other & 0o4:
                problems.append("%s is %s (others can't read it)" % (shown, modestr(e.mode)))
            elif e.mode & 0o111 and not other & 0o1:
                problems.append("%s is %s (others can't run it)" % (shown, modestr(e.mode)))
        if e.kind in "-d" and other & 0o2 and not (e.kind == "d" and e.mode & 0o1000):
            problems.append("%s is world-writable (%s)" % (shown, modestr(e.mode)))
    if not problems:
        rep.passed(g, "no owner-only, set-id or world-writable surprises (%d entries)" % len(entries))
        return
    many = len(problems) > 20
    shown = problems[:12]
    text = "%d permission problems%s" % (len(problems), " (looks like a umask 077 build)" if many else "")
    rep.fail(g, text + "\n" + "\n".join(shown) + ("\n..." if len(problems) > len(shown) else ""))


def check_required(rep, entries):
    g = "boot-ssh-net"
    bad = []
    for path, kind in REQUIRED:
        e = entries.get(path)
        if e is None:
            bad.append("%s is missing" % path)
            continue
        r = resolve(entries, path)
        if kind == "l":
            if e.kind != "l":
                bad.append("%s should be a symlink" % path)
            elif r is None:
                bad.append("%s -> %s points at nothing in the image" % (path, e.target))
            continue
        if r is None or r == "external":
            bad.append("%s doesn't resolve" % path)
            continue
        if kind == "d" and r.kind != "d":
            bad.append("%s should be a directory" % path)
        elif kind in "xf" and r.kind != "-":
            bad.append("%s should be a file" % path)
        elif kind == "x" and not r.mode & 0o001:
            bad.append("%s isn't executable by everyone (%s)" % (path, modestr(r.mode)))
    if bad:
        rep.fail(g, "%d required paths wrong\n%s" % (len(bad), "\n".join(bad[:15])))
    else:
        rep.passed(g, "systemd, SSH, connman, dbus, the units and their links are all in place (%d paths)" % len(REQUIRED))


# ---- ELF: architecture, interpreter, shared libraries ------------------------------------


def elf_info(data):
    """(machine, interpreter or None, [needed], [runpath]) of an ELF64 file, None if it isn't one."""
    if data[:4] != b"\x7fELF" or len(data) < 64 or data[4] != 2:
        return None
    end = "<" if data[5] == 1 else ">"
    machine = struct.unpack_from(end + "H", data, 18)[0]
    phoff = struct.unpack_from(end + "Q", data, 32)[0]
    phentsize, phnum = struct.unpack_from(end + "HH", data, 54)
    loads, dyn, interp = [], None, None
    for i in range(phnum):
        off = phoff + i * phentsize
        if off + 56 > len(data):
            return machine, None, [], []
        p_type, _flags, p_off, p_vaddr, _pa, p_filesz, _ms, _al = struct.unpack_from(end + "IIQQQQQQ", data, off)
        if p_type == 1:
            loads.append((p_vaddr, p_off, p_filesz))
        elif p_type == 2:
            dyn = (p_off, p_filesz)
        elif p_type == 3:
            interp = data[p_off:p_off + p_filesz].split(b"\0", 1)[0].decode(errors="replace")
    needed, runpath = [], []
    if dyn:
        needed_off, strtab, run_off = [], None, []
        off = dyn[0]
        while off + 16 <= min(len(data), dyn[0] + dyn[1]):
            tag, val = struct.unpack_from(end + "qQ", data, off)
            if tag == 0:
                break
            if tag == 1:
                needed_off.append(val)
            elif tag == 5:
                strtab = val
            elif tag in (15, 29):
                run_off.append(val)
            off += 16
        if strtab is not None:
            for vaddr, foff, fsz in loads:
                if vaddr <= strtab < vaddr + fsz:
                    base = foff + (strtab - vaddr)
                    for n in needed_off:
                        s = data[base + n:base + n + 256].split(b"\0", 1)[0]
                        needed.append(s.decode(errors="replace"))
                    for n in run_off:
                        s = data[base + n:base + n + 512].split(b"\0", 1)[0]
                        runpath += [d for d in s.decode(errors="replace").split(":") if d]
                    break
    return machine, interp, needed, runpath


def find_lib(entries, name, dirs):
    for d in dirs + ["usr/lib"]:
        cand = "%s/%s" % (d, name)
        r = resolve(entries, cand)
        if r is not None and r != "external" and r.kind == "-":
            return cand
    return None


def check_elf(rep, entries, system, work):
    g = "libraries"
    dest = os.path.join(work, "elf")
    os.makedirs(dest, exist_ok=True)
    seen, problems = set(), []
    queue = [(p, []) for p in ELF_ROOTS]  # (path, search directories inherited from the loader)
    extract_files(system, dest, [p for p in ELF_ROOTS if p in entries])
    checked = 0
    while queue:
        path, inherited = queue.pop()
        if path in seen:
            continue
        seen.add(path)
        r = resolve(entries, path)
        if r is None or r == "external":
            problems.append("%s is not in the image" % path)
            continue
        real = os.path.join(dest, r.path)
        if not os.path.isfile(real):
            extract_files(system, dest, [r.path])
        try:
            with open(real, "rb") as f:
                data = f.read()
        except OSError:
            problems.append("%s can't be read from SYSTEM" % path)
            continue
        info = elf_info(data)
        if info is None:
            continue
        checked += 1
        machine, interp, needed, runpath = info
        origin = os.path.dirname(r.path)
        search = inherited + [d.replace("$ORIGIN", origin).replace("${ORIGIN}", origin).lstrip("/") for d in runpath]
        if machine != 183:
            problems.append("%s is not aarch64 (e_machine %d)" % (path, machine))
        if interp:
            ri = resolve(entries, interp.lstrip("/"))
            if ri is None:
                problems.append("%s: interpreter %s is missing" % (path, interp))
        new = []
        for n in needed:
            lib = find_lib(entries, n, search)
            if lib is None:
                problems.append("%s needs %s, which is not in the image" % (path, n))
            elif lib not in seen:
                new.append(lib)
        if new:
            extract_files(system, dest, [resolve(entries, n).path for n in new if resolve(entries, n)])
            queue.extend((n, search) for n in new)
    if problems:
        uniq = sorted(set(problems))
        rep.fail(g, "%d problems\n%s" % (len(uniq), "\n".join(uniq[:15])))
    else:
        rep.passed(g, "%d ELF files (systemd, sshd, connmand, dbus, tern-shell and their libraries): aarch64, all libraries present" % checked)
    return dest


# ---- units and the files SSH reads --------------------------------------------------------


def unit_exec_paths(text):
    paths = []
    for line in text.splitlines():
        m = re.match(r"^\s*Exec(?:Start|StartPre|StartPost)\s*=\s*(.*)$", line)
        if not m:
            continue
        cmd = m.group(1).strip().lstrip("-@+!:").strip()
        first = cmd.split()[0] if cmd.split() else ""
        if first.startswith("/"):
            paths.append(first)
    return paths


def check_units_and_ssh(rep, entries, system, work):
    g = "ssh"
    dest = os.path.join(work, "files")
    os.makedirs(dest, exist_ok=True)
    wanted = ["etc/passwd", "etc/group", "etc/ssh/sshd_config", "usr/cache/shadow", "etc/os-release"]
    wanted += ["usr/lib/systemd/system/" + u for u in CRITICAL_UNITS]
    wanted += ["usr/lib/tmpfiles.d/z_04_openssh.conf", "usr/share/services/sshd.conf", "usr/lib/systemd/system/tern.target"]
    extract_files(system, dest, [w for w in wanted if w in entries])
    for w in wanted:
        p = os.path.join(dest, w)
        if os.path.isfile(p):
            os.chmod(p, 0o600)

    bad = []
    # units: their programs
    for u in CRITICAL_UNITS:
        text = read_text(os.path.join(dest, "usr/lib/systemd/system", u))
        if text is None:
            bad.append("unit %s can't be read" % u)
            continue
        for p in unit_exec_paths(text):
            if p.split("/")[1] in ("storage", "run", "dev", "proc", "sys", "tmp", "flash"):
                continue
            r = resolve(entries, p.lstrip("/"))
            if r is None or (r != "external" and (r.kind != "-" or not r.mode & 0o001)):
                bad.append("%s runs %s, which is missing or not executable" % (u, p))
    # SSH: host keys, sshd_config, root's password
    keygen = read_text(os.path.join(dest, "usr/lib/systemd/system/sshd.service")) or ""
    if "ssh-keygen -A" not in keygen:
        bad.append("sshd.service no longer makes the host keys (ExecStartPre=ssh-keygen -A)")
    tmpf = read_text(os.path.join(dest, "usr/lib/tmpfiles.d/z_04_openssh.conf")) or ""
    if "/storage/.cache/ssh" not in tmpf or "/var/empty" not in tmpf:
        bad.append("tmpfiles z_04_openssh.conf doesn't create /storage/.cache/ssh and /var/empty")
    defaults = read_text(os.path.join(dest, "usr/lib/systemd/system/tern-sshd-defaults.service")) or ""
    if "/usr/share/services/sshd.conf" not in defaults:
        bad.append("tern-sshd-defaults.service no longer copies /usr/share/services/sshd.conf")
    cfg = read_text(os.path.join(dest, "etc/ssh/sshd_config")) or ""
    active = [ln.split("#", 1)[0].split() for ln in cfg.splitlines()]
    opts = {}
    for words in active:
        if len(words) >= 2:
            opts[words[0].lower()] = words[1].lower()
    if opts.get("permitrootlogin") == "no":
        bad.append("sshd_config: PermitRootLogin no (root is the only login)")
    if opts.get("passwordauthentication") == "no":
        bad.append("sshd_config: PasswordAuthentication no (no key is installed by the image)")
    if opts.get("usepam") == "yes" and "etc/pam.d/sshd" not in entries and "usr/lib/pam.d/sshd" not in entries:
        bad.append("sshd_config: UsePAM yes, and there is no PAM configuration for sshd")
    for k in ("allowusers", "allowgroups"):
        if k in opts:
            bad.append("sshd_config sets %s (the image has no users but root)" % k)
    for b in ("usr/sbin/sshd", "usr/bin/ssh-keygen"):
        p = os.path.join(work, "elf", b)
        try:
            with open(p, "rb") as f:
                if b"/storage/.cache/ssh/ssh_host_" not in f.read():
                    bad.append("%s has no host key directory under /storage/.cache/ssh (LibreELEC's keydir patch)" % b)
        except OSError:
            pass
    shadow = read_text(os.path.join(dest, "usr/cache/shadow")) or ""
    root_line = [ln for ln in shadow.splitlines() if ln.startswith("root:")]
    if not root_line:
        bad.append("usr/cache/shadow has no root line")
    else:
        h = root_line[0].split(":")[1] if len(root_line[0].split(":")) > 1 else ""
        if not h.startswith("$"):
            bad.append("usr/cache/shadow: root's password is locked or empty (no password login over SSH)")
    # users and groups the services run as
    passwd = read_text(os.path.join(dest, "etc/passwd")) or ""
    group = read_text(os.path.join(dest, "etc/group")) or ""
    users = {ln.split(":")[0]: ln.split(":") for ln in passwd.splitlines() if ln.count(":") >= 6}
    groups = {ln.split(":")[0]: ln.split(":") for ln in group.splitlines() if ln.count(":") >= 3}
    if "root" not in users or users["root"][2] != "0" or users["root"][5:7] != ["/storage", "/bin/sh"]:
        bad.append("etc/passwd: root is not 'root:x:0:0:...:/storage:/bin/sh'")
    for need in ("root",):
        if need not in groups:
            bad.append("etc/group has no %s" % need)
    for u, extra in (("dbus", "dbus"), ("system", "system")):
        if u not in users:
            bad.append("etc/passwd has no %s (connman/dbus run as it)" % u)
        if extra not in groups:
            bad.append("etc/group has no %s" % extra)
    if "netdev" not in groups:
        bad.append("etc/group has no netdev")
    if bad:
        rep.fail(g, "%d problems\n%s" % (len(bad), "\n".join(bad[:15])))
    else:
        rep.passed(g, "unit programs exist; sshd_config, host-key path, root's hash, users and groups are as the network and SSH need")
    return dest


def os_release_values(text):
    vals = {}
    for ln in (text or "").splitlines():
        m = re.match(r'^([A-Z_]+)="?(.*?)"?$', ln.strip())
        if m:
            vals[m.group(1)] = m.group(2)
    return vals


def check_identity(rep, files_dir, release_file):
    g = "identity"
    vals = os_release_values(read_text(os.path.join(files_dir, "etc/os-release")))
    bad = []
    if vals.get("ID") != "tern":
        bad.append("os-release ID is %r, not 'tern' (an installed Tern refuses it in the initramfs)" % vals.get("ID"))
    if vals.get("DISTRO_ARCH") != "RPi5.aarch64":
        bad.append("DISTRO_ARCH is %r, not RPi5.aarch64" % vals.get("DISTRO_ARCH"))
    if release_file and not release_file.startswith("RPi5.aarch64-"):
        bad.append("RELEASE %r is not for RPi5.aarch64" % release_file)
    if bad:
        rep.fail(g, "\n".join(bad))
    else:
        rep.passed(g, "Tern, RPi5.aarch64, %s" % vals.get("VERSION", "?"))
    return vals


# ---- the diff against the running system ------------------------------------------------


def load_reference(ref_dir):
    lst = read_text(os.path.join(ref_dir, "listing.lls"))
    if lst is None:
        return None
    return {
        "entries": parse_listing(lst),
        "os": os_release_values(read_text(os.path.join(ref_dir, "os-release"))),
        "passwd": read_text(os.path.join(ref_dir, "passwd")) or "",
        "group": read_text(os.path.join(ref_dir, "group")) or "",
        "md5": (read_text(os.path.join(ref_dir, "system.md5")) or "").strip(),
    }


def load_allow(extra):
    pats = list(extra)
    text = read_text(ALLOW_FILE)
    if text:
        for ln in text.splitlines():
            ln = ln.split("#", 1)[0].strip()
            if ln:
                pats.append(ln)
    return pats


def check_diff(rep, entries, ref, files_dir, vals, allow):
    g = "vs-running"
    old = ref["entries"]
    removed, changed = [], []
    for path, oe in old.items():
        if not any(path == p or path.startswith(p + "/") for p in PROTECTED_PREFIXES):
            continue
        ne = entries.get(path)
        if ne is None:
            if not any(fnmatch.fnmatchcase(path, a) for a in allow):
                removed.append(path)
        elif ne.ident() != oe.ident() and not any(fnmatch.fnmatchcase(path, a) for a in allow):
            if oe.kind == "l" and ne.kind == "l":
                continue  # a link's own mode is meaningless
            changed.append("%s: %s %s %s/%s -> %s %s %s/%s" % (path or "/", oe.kind, modestr(oe.mode), oe.owner, oe.group, ne.kind, modestr(ne.mode), ne.owner, ne.group))
    # whole image: modes of what both have (a umask or a recipe change anywhere)
    also = []
    for path, oe in old.items():
        ne = entries.get(path)
        if ne is None or path in {c.split(":")[0] for c in changed}:
            continue
        if oe.kind != "l" and ne.kind != "l" and oe.ident() != ne.ident():
            also.append(path)
    if removed:
        rep.fail(g, "%d files gone from the running system's SSH/network/boot directories (allow: update-gate.allow)\n%s" % (len(removed), "\n".join(sorted(removed)[:15])))
    else:
        rep.passed(g, "nothing removed under etc, usr/sbin, usr/bin, usr/lib/systemd, openssh, connman, dbus")
    if changed:
        rep.fail(g, "%d changed modes or owners in those directories\n%s" % (len(changed), "\n".join(sorted(changed)[:15])))
    else:
        rep.passed(g, "no mode or owner changed in those directories")
    if also:
        if len(also) > 10:
            rep.fail(g, "%d more files elsewhere changed mode or owner against the running system, e.g.\n%s" % (len(also), "\n".join(sorted(also)[:8])))
        else:
            rep.warn(g, "%d files elsewhere changed mode or owner: %s" % (len(also), ", ".join(sorted(also))))
    # distro, arch, project
    bad = []
    for k in ("ID", "NAME", "DISTRO_ARCH", "DISTRO_PROJECT", "DISTRO_DEVICE", "VERSION_ID"):
        if ref["os"].get(k) is not None and ref["os"].get(k) != vals.get(k):
            bad.append("%s: running %r, update %r" % (k, ref["os"].get(k), vals.get(k)))
    if bad:
        rep.fail(g, "LibreELEC base differs\n" + "\n".join(bad))
    else:
        rep.passed(g, "same distribution, project, device, architecture and version id as the running system")
    # users and groups
    def table(text):
        out = {}
        for ln in text.splitlines():
            f = ln.split(":")
            if len(f) >= 3:
                out[f[0]] = f[2]
        return out
    bad = []
    for label, a, b in (
        ("passwd", table(ref["passwd"]), table(read_text(os.path.join(files_dir, "etc/passwd")) or "")),
        ("group", table(ref["group"]), table(read_text(os.path.join(files_dir, "etc/group")) or "")),
    ):
        for name, ident in a.items():
            if name not in b:
                bad.append("%s: %s (id %s) is gone" % (label, name, ident))
            elif b[name] != ident:
                bad.append("%s: %s id %s -> %s" % (label, name, ident, b[name]))
    if bad:
        rep.fail(g, "users or groups changed\n" + "\n".join(bad[:10]))
    else:
        rep.passed(g, "every user and group of the running system is still there, with the same id")


# ---- KERNEL ---------------------------------------------------------------------------


def parse_cpio(data):
    """newc cpio archive in `data` (the first one found) to {name: (mode, content)}."""
    m = re.search(rb"070701[0-9A-Fa-f]{104}", data)
    if not m:
        return None
    off = m.start()
    entries = {}
    while True:
        h = data[off:off + 110]
        if len(h) < 110 or h[:6] != b"070701":
            return None
        try:
            f = [int(h[6 + 8 * k:14 + 8 * k], 16) for k in range(13)]
        except ValueError:
            return None
        mode, filesize, namesize = f[1], f[6], f[11]
        name = data[off + 110:off + 110 + namesize - 1].decode(errors="replace")
        off = (off + 110 + namesize + 3) & ~3
        body = data[off:off + filesize]
        off = (off + filesize + 3) & ~3
        if name == "TRAILER!!!":
            return entries
        entries[name.lstrip("./")] = (mode, body)


def check_kernel(rep, kernel, entries, box):
    g = "kernel"
    try:
        with open(kernel, "rb") as f:
            raw = f.read()
        data = gzip.decompress(raw) if raw[:2] == b"\x1f\x8b" else raw
    except (OSError, EOFError, gzip.BadGzipFile, zlib.error) as e:
        rep.fail(g, "KERNEL can't be unpacked: %s" % e, hard=True)
        return
    if data[56:60] != b"ARMd":
        rep.fail(g, "KERNEL is not an arm64 Image (no ARM\\x64 magic)", hard=True)
        return
    ver = re.search(rb"Linux version (\d+\.\d+\.\d+\S*)", data)
    version = ver.group(1).decode() if ver else None
    cpio = parse_cpio(data)
    if cpio is None:
        rep.fail(g, "no readable initramfs (cpio) inside KERNEL", hard=True)
        return
    bad = []
    for name, kind in INITRAMFS_REQUIRED:
        e = cpio.get(name)
        if e is None:
            bad.append("initramfs lacks %s" % name)
            continue
        fmt = stat.S_IFMT(e[0])
        if kind == "x" and not (fmt == stat.S_IFREG and e[0] & 0o111):
            bad.append("initramfs %s is not an executable file" % name)
        elif kind == "f" and fmt != stat.S_IFREG:
            bad.append("initramfs %s is not a file" % name)
        elif kind == "l" and fmt != stat.S_IFLNK:
            bad.append("initramfs %s is not a link" % name)
        elif kind == "c" and fmt != stat.S_IFCHR:
            bad.append("initramfs %s is not a character device" % name)
    init = cpio.get("init")
    if init and not init[1].startswith(b"#!/bin/sh"):
        bad.append("initramfs init does not start with #!/bin/sh")
    if init and b"get_os_release_value" not in init[1]:
        bad.append("initramfs init has lost Tern's distribution check (patches/libreelec/0001)")
    if bad:
        rep.fail(g, "\n".join(bad[:10]))
    else:
        rep.passed(g, "arm64 Image %s, initramfs of %d entries with init, busybox, fsck, Tern's distribution check" % (version or "?", len(cpio)))
    # the modules in SYSTEM must be this kernel's
    if version:
        mods = sorted(p for p in entries if re.fullmatch(r"usr/lib/kernel-overlays/base/lib/modules/[^/]+", p))
        have = [p.rsplit("/", 1)[1] for p in mods]
        if version not in have:
            rep.fail(g, "KERNEL is %s but SYSTEM has modules for %s: no driver would load" % (version, ", ".join(have) or "none"))
        else:
            rep.passed(g, "SYSTEM's kernel modules are for %s" % version)
    # the running kernel
    want = box.get("kernel_md5") if box else None
    have = md5_of(kernel)
    if want is None:
        rep.warn(g, "KERNEL not compared with the box's (no --box-info)")
    elif want == have:
        rep.passed(g, "KERNEL is identical to the running one (%s)" % have)
    else:
        rep.fail(
            g,
            "KERNEL differs from the running one (%s, update %s): a new kernel (the pin moved or\n"
            "it was rebuilt) is the riskiest part of an update; only with --force" % (want, have),
        )


# ---- the box ---------------------------------------------------------------------------


def read_box_info(path):
    info = {}
    text = read_text(path) or ""
    for ln in text.splitlines():
        if "=" in ln:
            k, v = ln.split("=", 1)
            info[k.strip()] = v.strip()
    return info


def check_box(rep, box, tar_path):
    g = "box"
    if not box:
        return
    stale = box.get("update_dir", "")
    if stale:
        rep.fail(g, "/storage/.update is not empty (%s): a leftover would be applied or would switch checks off" % stale)
    else:
        rep.passed(g, "/storage/.update is empty (no leftover update, no .nocompat or .nocheck)")
    try:
        free = int(box.get("storage_free_kb", "0"))
    except ValueError:
        free = 0
    need = 3 * os.path.getsize(tar_path) // 1024 + 65536  # the tar, its unpacked files, margin
    if free < need:
        rep.fail(g, "/storage has %d MB free, the update needs about %d MB" % (free // 1024, need // 1024))
    else:
        rep.passed(g, "/storage has %d MB free (needs about %d MB)" % (free // 1024, need // 1024))


# ---- references --------------------------------------------------------------------------


def write_reference(system, entries_text, files_dir, dest):
    os.makedirs(dest, exist_ok=True)
    with open(os.path.join(dest, "listing.lls"), "w") as f:
        f.write(entries_text)
    for src, name in (("etc/os-release", "os-release"), ("etc/passwd", "passwd"), ("etc/group", "group")):
        p = os.path.join(files_dir, src)
        if os.path.isfile(p):
            shutil.copyfile(p, os.path.join(dest, name))
    with open(os.path.join(dest, "system.md5"), "w") as f:
        f.write(md5_of(system) + "\n")


def cmd_make_reference(args):
    rc, out, err = run_unsquashfs(["-lls", args.system])
    if rc != 0 or len(parse_listing(out)) < 1000:
        print("update-gate: can't read %s: %s" % (args.system, err.strip()[:200]), file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory(prefix="gate-ref-") as work:
        extract_files(args.system, work, ["etc/os-release", "etc/passwd", "etc/group"])
        write_reference(args.system, out, work, args.dir)
    return 0


def cmd_check(args):
    rep = Report()
    box = read_box_info(args.box_info) if args.box_info else None
    ref = None
    if args.reference:
        ref = load_reference(args.reference)
        if ref is None:
            print("update-gate: no reference in %s" % args.reference, file=sys.stderr)
            return 64
    with tempfile.TemporaryDirectory(prefix="update-gate-") as work:
        pkg = check_package(rep, args.tar, work)
        if pkg is None:
            rep.show()
            return rep.status()
        system, kernel, release = pkg
        res = read_system(rep, system)
        if res is None:
            rep.show()
            return rep.status()
        entries, listing_text = res
        check_permissions(rep, entries)
        check_required(rep, entries)
        check_elf(rep, entries, system, work)
        files_dir = check_units_and_ssh(rep, entries, system, work)
        vals = check_identity(rep, files_dir, release)
        if ref is not None:
            check_diff(rep, entries, ref, files_dir, vals, load_allow(args.allow_removed or []))
            if box and box.get("system_md5") and ref["md5"] and box["system_md5"] != ref["md5"]:
                rep.fail("vs-running", "the reference is of another SYSTEM than the one on the box")
        else:
            rep.fail("vs-running", "no reference of the running system to compare with (--reference)")
        check_kernel(rep, kernel, entries, box)
        check_box(rep, box, args.tar)
        if args.save_candidate and not rep.hard:
            write_reference(system, listing_text, files_dir, args.save_candidate)
    rep.show()
    return rep.status()


def main(argv=None):
    ap = argparse.ArgumentParser(prog="update-gate.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("tar")
    c.add_argument("--reference")
    c.add_argument("--box-info")
    c.add_argument("--allow-removed", action="append")
    c.add_argument("--save-candidate")
    r = sub.add_parser("make-reference")
    r.add_argument("system")
    r.add_argument("dir")
    args = ap.parse_args(argv)
    try:
        if args.cmd == "check":
            if not os.path.isfile(args.tar):
                print("update-gate: no such file: %s" % args.tar, file=sys.stderr)
                return 64
            return cmd_check(args)
        return cmd_make_reference(args)
    except Exception as e:  # noqa: BLE001
        # anything the checks didn't foresee (a package of a shape they don't know, a
        # corrupt member) is a damaged or unknown package: status 2, which --force can't
        # override. An uncaught exception would exit 1, the status --force does override.
        print("update-gate: the package could not be checked (%s: %s): refused for good"
              % (type(e).__name__, e), file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
