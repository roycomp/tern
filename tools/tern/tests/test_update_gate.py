#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests of the pre-install gate (tools/tern/update-gate.py) and of pi.sh's use of it.

    python3 -I -B tools/tern/tests/test_update_gate.py

The listing/ELF/cpio logic is tested on small synthetic data. The rest takes a real update
.tar from target/ (the newest one with a .sha256 file; TERN_TEST_TAR names another) and
builds crafted bad ones from it: a umask 077 SYSTEM (most files 0600/0700, which breaks every non-root service), one
without sshd, one without connman's unit, damaged ones. They need unsquashfs, mksquashfs and
fakeroot (squashfs-tools, fakeroot); the tests are skipped without them or without an image.
pi.sh is run with a fake ssh and scp, so nothing reaches a box.
"""

import glob
import gzip
import hashlib
import importlib.util
import os
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GATE = os.path.join(REPO, "tools", "tern", "update-gate.py")
PI = os.path.join(REPO, "tools", "tern", "pi.sh")

spec = importlib.util.spec_from_file_location("update_gate", GATE)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def sh(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, errors="replace", **kw)


def find_tar():
    env = os.environ.get("TERN_TEST_TAR")
    if env:
        return env
    tars = [t for t in glob.glob(os.path.join(REPO, "target", "*.tar")) if os.path.exists(t + ".sha256")]
    tars.sort(key=os.path.getmtime)
    return tars[-1] if tars else None


# ---- logic on small synthetic data ----------------------------------------------------------

LISTING = """\
drwxr-xr-x root/root                 3 2026-12-19 11:20 squashfs-root
lrwxrwxrwx root/root                 8 2026-12-19 11:20 squashfs-root/bin -> /usr/bin
drwxr-xr-x root/root                 3 2026-12-19 11:20 squashfs-root/usr
drwxr-xr-x root/root                 3 2026-12-19 11:20 squashfs-root/usr/bin
-rwsr-xr-x root/root            530120 2026-12-14 01:38 squashfs-root/usr/bin/busybox
lrwxrwxrwx root/root                 7 2026-12-14 01:38 squashfs-root/usr/bin/sh -> busybox
-rw------- root/root                 5 2026-12-19 11:19 squashfs-root/usr/share/tern-ssh/default-password
---------- root/root               252 2026-12-19 11:19 squashfs-root/usr/cache/shadow
-rwsr-x--- root/81               69856 2026-12-08 17:32 squashfs-root/usr/lib/dbus/dbus-daemon-launch-helper
drwxr-xr-x root/root                 1 2026-12-19 11:20 squashfs-root/etc
lrwxrwxrwx root/root                18 2026-12-19 11:20 squashfs-root/etc/shadow -> /storage/.cache/shadow
crw------- root/root              5,1 2026-12-19 11:20 squashfs-root/dev/console
-rw-r--r-- root/root                 1 2026-12-19 11:20 squashfs-root/with space/a file -> not a link
"""


class Logic(unittest.TestCase):
    def test_parse_and_resolve(self):
        e = gate.parse_listing(LISTING)
        self.assertEqual(e[""].kind, "d")
        self.assertEqual(e["usr/bin/busybox"].mode, 0o4755)
        self.assertEqual(e["usr/cache/shadow"].mode, 0)
        self.assertEqual(e["usr/lib/dbus/dbus-daemon-launch-helper"].group, "81")
        self.assertEqual(e["with space/a file -> not a link"].kind, "-")
        self.assertEqual(gate.resolve(e, "bin/sh").path, "usr/bin/busybox")
        self.assertEqual(gate.resolve(e, "etc/shadow"), "external")
        self.assertIsNone(gate.resolve(e, "usr/bin/nothing"))

    def test_permissions_allow_list_and_umask_077(self):
        e = gate.parse_listing(LISTING)
        rep = gate.Report()
        gate.check_permissions(rep, e)
        self.assertEqual(rep.status(), 0, rep.rows)
        # the same tree as a umask 077 build leaves it
        for x in e.values():
            if x.kind in "-d" and x.path not in gate.PRIVATE_FILES and x.path not in gate.SETID_FILES:
                x.mode &= 0o700
        rep = gate.Report()
        gate.check_permissions(rep, e)
        self.assertEqual(rep.status(), 1)
        self.assertIn("others can't", rep.rows[0][3])

    def test_unexpected_private_and_setid(self):
        e = gate.parse_listing(LISTING)
        e["usr/share/tern-ssh/default-password"].mode = 0o644  # allow-listed as 0600 only
        e["usr/bin/busybox"].mode = 0o755  # lost its set-id bit
        rep = gate.Report()
        gate.check_permissions(rep, e)
        text = rep.rows[0][3]
        self.assertIn("default-password", text)
        self.assertIn("busybox", text)

    def test_unit_exec_paths(self):
        text = "[Service]\nExecStartPre=-/usr/bin/a -x\nExecStart=!!/bin/sh -c 'x'\nExecStop=/no\n"
        self.assertEqual(gate.unit_exec_paths(text), ["/usr/bin/a", "/bin/sh"])

    def test_elf_of_a_host_binary_is_not_aarch64(self):
        with open(sys.executable, "rb") as f:
            info = gate.elf_info(f.read())
        if info is None:
            self.skipTest("not an ELF64")
        machine, interp, needed, _run = info
        if machine == 183:
            self.skipTest("the host is aarch64")
        self.assertNotEqual(machine, 183)

    def test_cpio(self):
        def ent(name, mode, body=b""):
            h = "070701" + "".join("%08X" % v for v in (1, mode, 0, 0, 1, 0, len(body), 0, 0, 0, 0, len(name) + 1, 0))
            raw = h.encode() + name.encode() + b"\0"
            raw += b"\0" * (-len(raw) % 4) + body
            return raw + b"\0" * (-len(raw) % 4)

        blob = b"junk" + ent("init", 0o100755, b"#!/bin/sh\n") + ent("TRAILER!!!", 0)
        c = gate.parse_cpio(blob)
        self.assertEqual(c["init"][1], b"#!/bin/sh\n")
        self.assertIsNone(gate.parse_cpio(b"nothing here"))

    def test_diff_removed_and_changed(self):
        old = gate.parse_listing(LISTING)
        new = gate.parse_listing(LISTING)
        del new["usr/bin/sh"]
        new["usr/bin/busybox"].mode = 0o755
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "etc"))
            for n in ("passwd", "group", "os-release"):
                open(os.path.join(d, "etc", n), "w").write("")
            ref = {"entries": old, "os": {"ID": "tern", "DISTRO_ARCH": "RPi5.aarch64"}, "passwd": "root:x:0:0:r:/:/bin/sh\n", "group": "", "md5": ""}
            rep = gate.Report()
            gate.check_diff(rep, new, ref, d, {"ID": "tern", "DISTRO_ARCH": "RPi4.aarch64"}, [])
            text = "\n".join(r[3] for r in rep.rows if r[0] == "FAIL")
            self.assertIn("usr/bin/sh", text)  # removed
            self.assertIn("usr/bin/busybox", text)  # mode changed
            self.assertIn("DISTRO_ARCH", text)
            self.assertIn("root", text)  # user gone
            rep = gate.Report()
            gate.check_diff(rep, new, ref, d, {"ID": "tern", "DISTRO_ARCH": "RPi5.aarch64"}, ["usr/bin/sh"])
            self.assertNotIn("usr/bin/sh ", "\n".join(r[3] for r in rep.rows if r[0] == "FAIL"))


# ---- real images ----------------------------------------------------------------------------


class Fixtures:
    """The good tar and variants of it, built once under one temporary directory."""

    def __init__(self):
        self.tar = find_tar()
        self.ok = bool(self.tar) and all(shutil.which(t) for t in ("unsquashfs", "mksquashfs", "fakeroot"))
        if not self.ok:
            return
        self.dir = tempfile.mkdtemp(prefix="gate-test-")
        self.system = os.path.join(self.dir, "SYSTEM")
        self.kernel = os.path.join(self.dir, "KERNEL")
        with tarfile.open(self.tar) as tf:
            for m in tf:
                if m.name.endswith("/target/SYSTEM") or m.name.endswith("/target/KERNEL"):
                    with open(os.path.join(self.dir, os.path.basename(m.name)), "wb") as f:
                        shutil.copyfileobj(tf.extractfile(m), f)
        self.ref = os.path.join(self.dir, "ref")
        sh(["python3", "-I", "-B", GATE, "make-reference", self.system, self.ref])
        self.facts = os.path.join(self.dir, "box-info")
        self.write_facts(self.facts)

    def write_facts(self, path, **over):
        d = {
            "kernel_md5": md5(self.kernel),
            "system_md5": md5(self.system),
            "update_dir": "",
            "storage_free_kb": "50000000",
            "version": "old",
            "tern_shell": "active",
        }
        d.update(over)
        with open(path, "w") as f:
            f.write("".join("%s=%s\n" % kv for kv in d.items()))

    def variant_system(self, name, mutate):
        """A SYSTEM made from the good one by a shell fragment run in its extracted tree."""
        tree = os.path.join(self.dir, "tree-" + name)
        st = os.path.join(self.dir, "st-" + name)
        out = os.path.join(self.dir, "SYSTEM-" + name)
        sh(["fakeroot", "-s", st, "unsquashfs", "-q", "-no-xattrs", "-d", tree, self.system])
        r = sh([
            "fakeroot", "-i", st, "sh", "-c",
            'cd "$1" && chmod 600 usr/cache/shadow && %s && chmod 000 usr/cache/shadow && cd .. && mksquashfs "$1" "$2" -noappend -comp zstd -Xcompression-level 3 -no-xattrs -quiet -b 1M' % mutate,
            "sh", tree, out,
        ])
        shutil.rmtree(tree, ignore_errors=True)
        if not os.path.exists(out):
            raise RuntimeError("variant %s: %s" % (name, r.stderr[-300:]))
        return out

    def make_tar(self, name, system=None, kernel=None, fix_md5=True, sidecar=True):
        """The good tar with another SYSTEM and/or KERNEL; its .md5 files and .sha256 follow."""
        out = os.path.join(self.dir, name + ".tar")
        with tarfile.open(self.tar) as src, tarfile.open(out, "w") as dst:
            for m in src:
                data = None
                if m.name.endswith("/target/SYSTEM") and system:
                    data = system
                elif m.name.endswith("/target/KERNEL") and kernel:
                    data = kernel
                elif m.name.endswith("/target/SYSTEM.md5") and system and fix_md5:
                    data = ("%s  target/SYSTEM\n" % md5(system)).encode()
                elif m.name.endswith("/target/KERNEL.md5") and kernel and fix_md5:
                    data = ("%s  target/KERNEL\n" % md5(kernel)).encode()
                if data is None:
                    dst.addfile(m, src.extractfile(m) if m.isreg() else None)
                elif isinstance(data, bytes):
                    m.size = len(data)
                    import io

                    dst.addfile(m, io.BytesIO(data))
                else:
                    m.size = os.path.getsize(data)
                    with open(data, "rb") as f:
                        dst.addfile(m, f)
        if sidecar:
            with open(out + ".sha256", "w") as f:
                f.write("%s  %s\n" % (sha256(out), os.path.basename(out)))
        return out

    def run_gate(self, tar, facts=None, ref=None):
        args = ["python3", "-I", "-B", GATE, "check", tar, "--reference", ref or self.ref, "--box-info", facts or self.facts]
        r = sh(args)
        return r.returncode, r.stdout + r.stderr


def read_bytes(path):
    with open(path, "rb") as f:
        return f.read()


def md5(path):
    return gate.md5_of(path)


def sha256(path):
    return gate.sha256_of(path)


FX = None


def setUpModule():
    global FX
    FX = Fixtures()


def tearDownModule():
    if FX is not None and FX.ok:
        shutil.rmtree(FX.dir, ignore_errors=True)


@unittest.skipUnless(shutil.which("unsquashfs"), "needs squashfs-tools")
class RealImages(unittest.TestCase):
    def setUp(self):
        if not FX.ok:
            self.skipTest("no update .tar in target/, or no unsquashfs/mksquashfs/fakeroot")

    def test_good_image_passes(self):
        rc, out = FX.run_gate(FX.tar)
        self.assertEqual(rc, 0, out)
        self.assertIn("gate: OK", out)

    def test_umask_077_image_is_refused(self):
        sysimg = FX.variant_system("umask077", "find . ! -type l -exec chmod go-rwx {} +")
        tar = FX.make_tar("umask077", system=sysimg)
        rc, out = FX.run_gate(tar)
        self.assertEqual(rc, 1, out)
        self.assertIn("umask 077", out)
        self.assertIn("others can't", out)

    def test_image_without_sshd_is_refused(self):
        sysimg = FX.variant_system("nosshd", "rm usr/sbin/sshd")
        rc, out = FX.run_gate(FX.make_tar("nosshd", system=sysimg))
        self.assertEqual(rc, 1, out)
        self.assertIn("usr/sbin/sshd is missing", out)

    def test_image_without_connman_unit_is_refused(self):
        sysimg = FX.variant_system("noconnman", "rm usr/lib/systemd/system/connman.service")
        rc, out = FX.run_gate(FX.make_tar("noconnman", system=sysimg))
        self.assertEqual(rc, 1, out)
        self.assertIn("connman.service", out)

    def test_image_with_a_library_missing_is_refused(self):
        sysimg = FX.variant_system("nolib", "rm usr/lib/libcrypto.so.3 2>/dev/null || rm $(ls usr/lib/libcrypto.so.*.* | head -1)")
        rc, out = FX.run_gate(FX.make_tar("nolib", system=sysimg))
        self.assertEqual(rc, 1, out)
        self.assertIn("sshd needs libcrypto", out)

    def test_image_with_root_password_locked_is_refused(self):
        sysimg = FX.variant_system("locked", "sed -i 's/^root:[^:]*:/root:*:/' usr/cache/shadow")
        rc, out = FX.run_gate(FX.make_tar("locked", system=sysimg))
        self.assertEqual(rc, 1, out)
        self.assertIn("root's password is locked", out)

    def test_damaged_package_is_refused_for_good(self):
        # one byte of SYSTEM changed, its .md5 left as it was
        bad = os.path.join(FX.dir, "SYSTEM-flipped")
        shutil.copyfile(FX.system, bad)
        with open(bad, "r+b") as f:
            f.seek(4096)
            b = f.read(1)
            f.seek(4096)
            f.write(bytes([b[0] ^ 1]))
        rc, out = FX.run_gate(FX.make_tar("flipped", system=bad, fix_md5=False))
        self.assertEqual(rc, 2, out)
        self.assertIn("SYSTEM md5", out)

    def test_wrong_tar_sha256_is_refused_for_good(self):
        tar = FX.make_tar("badsha")
        with open(tar + ".sha256", "w") as f:
            f.write("0" * 64 + "  x.tar\n")
        rc, out = FX.run_gate(tar)
        self.assertEqual(rc, 2, out)
        self.assertIn("sha256", out)

    def test_no_sha256_file_is_refused_for_good(self):
        rc, out = FX.run_gate(FX.make_tar("nosha", sidecar=False))
        self.assertEqual(rc, 2, out)

    def test_unreadable_squashfs_is_refused_for_good(self):
        trunc = os.path.join(FX.dir, "SYSTEM-trunc")
        with open(FX.system, "rb") as s, open(trunc, "wb") as d:
            d.write(s.read(2 << 20))
        rc, out = FX.run_gate(FX.make_tar("trunc", system=trunc))
        self.assertEqual(rc, 2, out)
        self.assertIn("squashfs", out)

    def test_changed_kernel_is_refused(self):
        raw = gzip.decompress(read_bytes(FX.kernel))
        k = os.path.join(FX.dir, "KERNEL-changed")
        with open(k, "wb") as f:
            f.write(gzip.compress(raw + b"\0" * 16))
        rc, out = FX.run_gate(FX.make_tar("kchanged", kernel=k))
        self.assertEqual(rc, 1, out)
        self.assertIn("KERNEL differs from the running one", out)

    def test_kernel_without_the_distribution_check_is_refused(self):
        raw = gzip.decompress(read_bytes(FX.kernel))
        self.assertIn(b"get_os_release_value", raw)
        k = os.path.join(FX.dir, "KERNEL-nocheck")
        with open(k, "wb") as f:
            f.write(gzip.compress(raw.replace(b"get_os_release_value", b"get_os_release_valuf")))
        rc, out = FX.run_gate(FX.make_tar("knocheck", kernel=k))
        self.assertEqual(rc, 1, out)
        self.assertIn("distribution check", out)

    def test_kernel_that_is_not_an_image_is_refused_for_good(self):
        k = os.path.join(FX.dir, "KERNEL-junk")
        with open(k, "wb") as f:
            f.write(gzip.compress(b"x" * 4096))
        rc, out = FX.run_gate(FX.make_tar("kjunk", kernel=k))
        self.assertEqual(rc, 2, out)

    def test_a_kernel_that_is_a_directory_is_refused_for_good(self):
        # an exception nobody foresaw must exit 2 (--force can't override), not Python's 1
        out = os.path.join(FX.dir, "kdir.tar")
        with tarfile.open(FX.tar) as src, tarfile.open(out, "w") as dst:
            for m in src:
                if m.name.endswith("/target/KERNEL"):
                    m.type, m.size, m.mode = tarfile.DIRTYPE, 0, 0o755
                    dst.addfile(m)
                else:
                    dst.addfile(m, src.extractfile(m) if m.isreg() else None)
        with open(out + ".sha256", "w") as f:
            f.write("%s  %s\n" % (sha256(out), os.path.basename(out)))
        rc, o = FX.run_gate(out)
        self.assertEqual(rc, 2, o)

    def test_a_kernel_with_a_corrupt_gzip_stream_is_refused_for_good(self):
        k = os.path.join(FX.dir, "KERNEL-zlib")
        good = gzip.compress(b"x" * 100000)
        with open(k, "wb") as f:
            f.write(good[:20] + bytes(b ^ 0x55 for b in good[20:60]) + good[60:])
        rc, o = FX.run_gate(FX.make_tar("kzlib", kernel=k))
        self.assertEqual(rc, 2, o)

    def test_leftover_update_on_the_box_is_refused(self):
        facts = os.path.join(FX.dir, "box-stale")
        FX.write_facts(facts, update_dir=".nocompat")
        rc, out = FX.run_gate(FX.tar, facts=facts)
        self.assertEqual(rc, 1, out)
        self.assertIn(".nocompat", out)

    def test_another_architecture_is_refused(self):
        ref = os.path.join(FX.dir, "ref-rpi4")
        shutil.copytree(FX.ref, ref)
        p = os.path.join(ref, "os-release")
        text = open(p).read().replace("RPi5.aarch64", "RPi4.aarch64")
        open(p, "w").write(text)
        rc, out = FX.run_gate(FX.tar, ref=ref)
        self.assertEqual(rc, 1, out)
        self.assertIn("DISTRO_ARCH", out)

    def test_the_reference_of_another_system_is_refused(self):
        facts = os.path.join(FX.dir, "box-other")
        FX.write_facts(facts, system_md5="0" * 32)
        rc, out = FX.run_gate(FX.tar, facts=facts)
        self.assertEqual(rc, 1, out)


# ---- pi.sh with a fake ssh and scp -------------------------------------------------------------

FAKE_SSH = r"""#!/bin/sh
echo "ssh $*" >>"$STUB_DIR/log"
for last; do :; done
case "$last" in
  *kernel_md5*) cat "$STUB_FACTS" ;;
  "cat /flash/SYSTEM") cat "$STUB_SYSTEM" ;;
  sha256sum*) echo "$STUB_COPY_SHA  x" ;;
  *"rm -f"*) touch "$STUB_DIR/removed-part" ;;
  *"mv "*) touch "$STUB_DIR/moved" ;;
  *reboot*) touch "$STUB_DIR/rebooted" ;;
  *VERSION*)
    if [ -f "$STUB_DIR/rebooted" ] && [ -z "$STUB_NO_REBOOT" ]; then
      n=$(cat "$STUB_DIR/n" 2>/dev/null || echo 0); n=$((n + 1)); echo $n >"$STUB_DIR/n"
      if [ $n -le 2 ] || [ -n "$STUB_NEVER" ]; then exit 255; fi
      echo "$STUB_NEW_VERSION"
    else
      echo old
    fi ;;
  *is-active*) echo "$STUB_SHELL" ;;
  *) echo "unexpected ssh: $last" >>"$STUB_DIR/log"; exit 99 ;;
esac
"""

FAKE_SCP = r"""#!/bin/sh
echo "scp $*" >>"$STUB_DIR/log"
touch "$STUB_DIR/copied"
"""


@unittest.skipUnless(shutil.which("unsquashfs"), "needs squashfs-tools")
class PiScript(unittest.TestCase):
    def setUp(self):
        if not FX.ok:
            self.skipTest("no update .tar in target/, or no unsquashfs/mksquashfs/fakeroot")
        self.d = tempfile.mkdtemp(prefix="pi-test-")
        self.bin = os.path.join(self.d, "bin")
        os.makedirs(self.bin)
        for name, text in (("ssh", FAKE_SSH), ("scp", FAKE_SCP)):
            p = os.path.join(self.bin, name)
            with open(p, "w") as f:
                f.write(text)
            os.chmod(p, 0o755)
        self.cache = os.path.join(self.d, "cache")
        os.makedirs(os.path.join(self.cache, "tern", "known-good"))
        shutil.copytree(FX.ref, os.path.join(self.cache, "tern", "known-good", md5(FX.system)))
        self.facts = os.path.join(self.d, "facts")
        FX.write_facts(self.facts)
        v = [ln for ln in open(os.path.join(FX.ref, "os-release")) if ln.startswith("VERSION=")][0]
        self.version = v.split("=", 1)[1].strip().strip('"')

    def tearDown(self):
        shutil.rmtree(self.d, ignore_errors=True)

    def pi(self, *args, tar=None, **env):
        e = dict(os.environ)
        e.update(
            PATH=self.bin + os.pathsep + e["PATH"],
            TERN_HOST="203.0.113.1",
            XDG_CACHE_HOME=self.cache,
            STUB_DIR=self.d,
            STUB_FACTS=self.facts,
            STUB_SYSTEM=FX.system,
            STUB_COPY_SHA=sha256(tar or FX.tar),
            STUB_NEW_VERSION=self.version,
            STUB_SHELL="active",
            TERN_UPDATE_POLL="0",
            TERN_UPDATE_TIMEOUT="3",
            HOME=self.d,
        )
        e.update({k: str(v) for k, v in env.items()})
        # no controlling terminal: --force can't be confirmed
        r = subprocess.run(["bash", PI, *args], env=e, capture_output=True, text=True, errors="replace", start_new_session=True, stdin=subprocess.DEVNULL)
        return r.returncode, r.stdout + r.stderr

    def seen(self, name):
        return os.path.exists(os.path.join(self.d, name))

    def test_good_update_is_copied_checked_booted_and_recorded(self):
        rc, out = self.pi("update", FX.tar)
        self.assertEqual(rc, 0, out)
        self.assertTrue(self.seen("copied") and self.seen("moved") and self.seen("rebooted"), out)
        self.assertIn("recorded as known-good", out)
        # copied under a name the initramfs doesn't take until it was checked
        self.assertIn(".part", open(os.path.join(self.d, "log")).read())

    def test_later_copies_and_checks_but_never_reboots(self):
        rc, out = self.pi("update", "--later", FX.tar)
        self.assertEqual(rc, 0, out)
        self.assertTrue(self.seen("copied") and self.seen("moved"), out)
        self.assertIn("NOT rebooting", out)
        log = open(os.path.join(self.d, "log")).read()
        self.assertNotIn("reboot", log)
        self.assertIn(" -l ", log)

    def test_later_is_refused_by_the_gate_and_by_a_bad_copy_too(self):
        rc, out = self.pi("update", "--later", FX.tar, STUB_COPY_SHA="0" * 64)
        self.assertEqual(rc, 1, out)
        self.assertTrue(self.seen("removed-part"))
        self.assertFalse(self.seen("moved") or self.seen("rebooted"))
        tar = FX.make_tar("pi-later-nosha", sidecar=False)
        os.remove(os.path.join(self.d, "copied"))
        rc, out = self.pi("update", "--later", tar)
        self.assertEqual(rc, 1, out)
        self.assertFalse(self.seen("copied") or self.seen("rebooted"))

    def test_gate_command_changes_nothing(self):
        rc, out = self.pi("gate", FX.tar)
        self.assertEqual(rc, 0, out)
        self.assertFalse(self.seen("copied") or self.seen("moved") or self.seen("rebooted"))

    def test_refused_update_touches_nothing(self):
        sysimg = FX.variant_system("pi-umask077", "find . ! -type l -exec chmod go-rwx {} +")
        tar = FX.make_tar("pi-umask077", system=sysimg)
        rc, out = self.pi("update", tar, tar=tar)
        self.assertEqual(rc, 1, out)
        self.assertIn("nothing was copied", out)
        self.assertFalse(self.seen("copied") or self.seen("moved") or self.seen("rebooted"))
        log = open(os.path.join(self.d, "log")).read()
        self.assertNotIn("reboot", log)

    def test_force_needs_a_typed_confirmation_on_a_terminal(self):
        sysimg = FX.variant_system("pi-nosshd", "rm usr/sbin/sshd")
        tar = FX.make_tar("pi-nosshd", system=sysimg)
        rc, out = self.pi("update", "--force", tar, tar=tar)
        self.assertEqual(rc, 1, out)
        self.assertIn("needs a terminal", out)
        self.assertFalse(self.seen("copied"))

    def test_force_does_not_override_a_damaged_package(self):
        rc, out = self.pi("update", "--force", FX.make_tar("pi-nosha", sidecar=False))
        self.assertEqual(rc, 1, out)
        self.assertFalse(self.seen("copied"))

    def test_a_bad_copy_is_removed_and_the_box_not_rebooted(self):
        rc, out = self.pi("update", FX.tar, STUB_COPY_SHA="0" * 64)
        self.assertEqual(rc, 1, out)
        self.assertTrue(self.seen("copied") and self.seen("removed-part"))
        self.assertFalse(self.seen("moved") or self.seen("rebooted"))

    def test_no_ssh_after_the_reboot_is_reported(self):
        rc, out = self.pi("update", FX.tar, STUB_NEVER="1", TERN_UPDATE_TIMEOUT="1")
        self.assertEqual(rc, 3, out)
        self.assertIn("NO SSH", out)

    def test_a_box_that_does_not_reboot_gets_the_copy_removed(self):
        # the fake ssh never answers "reboot" by going down: VERSION keeps saying "old"
        rc, out = self.pi("update", FX.tar, STUB_NO_REBOOT="1", TERN_UPDATE_DOWN_TIMEOUT="1")
        self.assertEqual(rc, 6, out)
        self.assertIn("the copy was removed", out)
        self.assertIn("rm -f '/storage/.update/%s'" % os.path.basename(FX.tar),
                      open(os.path.join(self.d, "log")).read())

    def test_an_update_that_was_not_applied_is_reported(self):
        rc, out = self.pi("update", FX.tar, STUB_NEW_VERSION="old")
        self.assertEqual(rc, 4, out)

    def test_tern_shell_not_active_is_not_recorded(self):
        rc, out = self.pi("update", FX.tar, STUB_SHELL="failed", TERN_UPDATE_SHELL_TIMEOUT="1")
        self.assertEqual(rc, 5, out)
        self.assertNotIn("pi.sh: OK:", out)
        

    def test_no_update_without_the_tar_suffix(self):
        rc, out = self.pi("update", FX.tar + ".sha256")
        self.assertEqual(rc, 1, out)


if __name__ == "__main__":
    unittest.main(verbosity=1)
