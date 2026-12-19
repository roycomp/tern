# 0019: Every update passes a gate

Status: accepted 2026-12-19.

Why: an image built under `umask 077` (most of SYSTEM `0600`/`0700`) broke every service that
doesn't run as root and the network, so the box had no SSH. LibreELEC's update keeps no copy of
the old KERNEL and SYSTEM, so a system that boots badly is undone only by a fresh flash. The
files an update carries can be checked before they are copied, so they are.

## Decision

`tools/tern/pi.sh update` runs `tools/tern/update-gate.py` first and copies nothing unless every
check passes; `pi.sh gate <tar>` runs the same checks and writes nothing to the box. The checks:

- **package**: the tar's sha256 equals its `.sha256` file (missing = refused); one top
  directory, plain files and directories only; `KERNEL` and `SYSTEM` md5 equal their `.md5`
  files, which name `target/KERNEL`, `target/SYSTEM` as the initramfs expects.
- **squashfs**: `unsquashfs -s` and `-lls` read it; compression the kernel can mount.
- **permissions**: every file is readable by others (and runnable by others if it is by its
  owner), every directory enterable, nothing set-id or world-writable that isn't on the list.
  The allow-lists are in the script: `usr/cache/shadow` (`0000`/`0600`),
  `usr/share/tern-shell/keys.conf`, `usr/share/tern-ssh/default-password` (`0600`), busybox
  `4755`, dbus's launch helper `4750`. A umask 077 image fails this with thousands of lines.
- **boot-ssh-net**: the 61 paths SSH, connman/dbus, systemd and `tern-shell` need exist with
  the right kind and mode, including the units and the `.wants` links that enable them.
- **libraries**: systemd, journald, udevd, sshd (and `sshd-session`, `sshd-auth`),
  `ssh-keygen`, connmand, dbus-daemon, systemctl and `tern-shell` are ELF aarch64 and every
  `DT_NEEDED` library, transitively, and the interpreter, is in the image.
- **ssh**: the units' programs exist; `sshd.service` still makes the host keys; the tmpfiles
  file makes `/storage/.cache/ssh` and `/var/empty`; `sshd_config` doesn't turn off root or
  password login; root's hash in `usr/cache/shadow` isn't locked; `passwd`/`group` have root,
  dbus, system (connman) and netdev.
- **identity**: `ID=tern`, `DISTRO_ARCH=RPi5.aarch64`, `RELEASE` for it.
- **vs-running**: against the listing of the system now on the box, read-only: nothing removed
  from `etc`, `usr/sbin`, `usr/bin`, `usr/lib/systemd`, openssh, connman, dbus, udev, tmpfiles,
  `usr/share/services`, `usr/cache`, `usr/config` (a deliberate removal goes in
  `tools/tern/update-gate.allow`, reviewed with the change); no mode, owner or type changed
  there, and not more than 10 elsewhere; same ID, name, arch, project, device and
  `VERSION_ID`; every user and group of the running system still there with its id.
- **kernel**: KERNEL is an arm64 Image with an initramfs (cpio) holding `init` (with Tern's
  distribution check, patch 0001), busybox, `functions`, the fsck tools; SYSTEM's
  `lib/modules/<version>` is that kernel's; and **KERNEL is identical to the running one**
  (`md5sum /flash/kernel.img` on the box). A different kernel (a pin move, a rebuilt kernel)
  is refused: `--force` only.
- **box**: `/storage/.update/` is empty (a leftover, or `.nocompat`/`.nocheck`, which switch
  the initramfs' checks off, refuse), and `/storage` has room for the tar twice over.

The reference of the running system is `~/.cache/tern/known-good/<SYSTEM md5>/` (its listing,
`os-release`, `passwd`, `group`). If it isn't there, `pi.sh` reads `/flash/SYSTEM` once over
SSH (`cat`, read-only), checks its md5 against the box's and makes it. After an update, the new
system's reference is recorded there once the box has come back.

Exit status of the script: 0 passed; 1 refused (`--force` may override); 2 refused for good (a
damaged package: sha256, md5, unreadable squashfs or kernel). `pi.sh update --force` shows the
failures and asks for a phrase typed **on the terminal** (read from `/dev/tty`: never from a
pipe or a script); it cannot override status 2.

The copy is made safer: the `.tar` goes to `/storage/.update/.<name>.part` (the initramfs only
looks at `*.tar`), its sha256 is compared on the box with the one here, and only then is it
renamed, synced and the box rebooted. A bad copy is removed and nothing reboots. After the
reboot `pi.sh` waits (default 15 min, `TERN_UPDATE_TIMEOUT`): the box goes down, SSH answers
with the new `VERSION`, `tern-shell` is active (2 min more); then it prints `OK` and records the
image as known-good. Otherwise it says what failed and exits 3 (no SSH), 4 (the old version
answers: the update was not applied), 5 (tern-shell not active), 6 (the box did not reboot).

The gate reads files; it can't tell that a new binary starts, that a service's logic is right,
or that a new kernel boots (it only lets the same kernel through).

## Tests

`python3 -I -B tools/tern/tests/test_update_gate.py` (about a minute; needs an update `.tar` in
`target/`, `unsquashfs`, `mksquashfs`, `fakeroot`): logic on synthetic listings, ELF and cpio;
bad images made from a good one (umask 077; no sshd; no connman unit; a missing `libcrypto`; a
locked root password; a flipped byte; a wrong `.sha256`; a truncated SYSTEM; a changed or
broken KERNEL; a leftover update on the box; another architecture); and `pi.sh` run with a fake
`ssh` and `scp`.
