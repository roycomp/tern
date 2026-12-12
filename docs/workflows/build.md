# Building, flashing and updating Tern

Tern builds and installs exactly like LibreELEC. Decisions behind this:
[ADR-0002](../decisions/0002-tern-identity.md) (identity, splash, updates) and, on this branch
(`study/replacing-kodi`), [ADR-0008](../decisions/0008-tern-shell-no-kodi.md): no Kodi, Tern's
own program `tern-shell` instead. **The user does all flashing and updating of the Pi**;
nothing here is run against the user's Pi.

## Build

```bash
cd tern
make image          # = DISTRO=Tern PROJECT=RPi DEVICE=RPi5 ARCH=aarch64 ./scripts/image mkimage
```

- Host packages: `./scripts/checkdeps`, plus `libcrypt-dev` and `rpcsvc-proto` on Ubuntu 26.10
  ([overview](../libreelec/overview.md#host-and-ci)).
- Build directory: `build.Tern-RPi5.aarch64-13.0-devel/`. The first build takes a few hours;
  later builds rebuild only what changed. The first build of `tern-shell` also builds
  LibreELEC's Rust toolchain (`llvm:host`, `rust:host`, `cargo:host`).
- **A source download fails** ("Cannot get … sources"): the package's site may be down and
  LibreELEC's mirror may not have that version yet. Fetch the same file from another official
  location into a scratch folder and check `sha256sum` against the recipe's `PKG_SHA256`. Only
  if it matches, move it to `sources/<pkg>/` and write `<file>.sha256` (the hash) and
  `<file>.url` (where it came from) next to it, then re-run. (`get` trusts the `.sha256` file
  without re-hashing, so never skip the check.)
- **Personal images** (private settings preset): put them in the gitignored
  `.libreelec/options`, never in git or the knowledge base. An image built with one contains
  it, so it is for its owner only. A change takes effect at the next `make image`.
  - `TERN_MEDIA_MOUNT="nfs://host/export/path"` or `"smb://host/share/path"`: the test media
    share (see [Test media](#test-media-milestone-0)).
  - `TERN_MDBLIST_KEY` (MDBList ratings) belongs to `master`'s Kodi and has no effect here.
- Output in `target/`, named `Tern-RPi5.aarch64-<version>`:
  - `….img.gz` (+ `.sha256`): the **SD card image**, for a fresh install.
  - `….tar` (+ `.sha256`): the **update file**, for an installed system.
  - `….kernel` / `….system`: intermediate files, not needed.

## What the image is on this branch

- `distributions/Tern/options` sets `MEDIACENTER="no"`: no Kodi, no skin, no settings add-on
  (`DISTRO_PKG_SETTINGS=""`). LibreELEC's Kodi recipes stay in the tree, unbuilt and at their
  upstream text, so syncing with LibreELEC stays free of conflicts.
- Tern's packages: `tern-shell` (the program, its boot target, SSH on by default, the test
  media mount) and `tern-sleep` (the bootloader's CEC wake). `tern-shell` depends on what Kodi
  used to bring in and the program needs: `ffmpeg`, `libdrm`, `alsa-lib`, plus `v4l-utils`
  (`cec-ctl`, `v4l2-ctl`, `edid-decode`) and `nss-mdns` (`.local` names).
- FFmpeg is built as for Kodi: its recipe keys on the project, not on Kodi. `PROJECT=RPi` adds
  the `rpi` patch set and `--enable-sand`; `GRAPHIC_DRIVERS="vc4"` (`projects/RPi/options`)
  makes `V4L2_SUPPORT=yes`, so `--enable-v4l2_m2m --enable-libdrm`, and `DEVICE=RPi5` adds
  `--enable-libudev --enable-v4l2-request` (the HEVC decoder); `DISPLAYSERVER="no"` adds
  `--enable-libdrm` again. `KODIPLAYER_DRIVER` is read only by Kodi's recipe.
- Not in the image any more (they came with Kodi): Mesa (GLES), libinput, libxkbcommon,
  libdisplay-info, libcec, libass, FreeType, fontconfig, HarfBuzz, curl. Add each as a
  `tern-shell` dependency when the program needs it.

## tern-shell: build, rebuild, test

| What | Where |
|---|---|
| Recipe | `packages/tern/tern-shell/package.mk` |
| Cargo workspace | `packages/tern/tern-shell/sources/` (`Cargo.toml`, `Cargo.lock`, `crates/tern-shell/`) |
| Units | `packages/tern/tern-shell/system.d/` (`tern.target`, `tern-shell.service`, `tern-sshd-defaults.service`) |

- Build only it: `./scripts/build_mt tern-shell`. The binary is
  `build.Tern-RPi5.aarch64-13.0-devel/build/tern-shell-<version>/.aarch64-libreelec-linux-gnu/target/aarch64-libreelec-linux-gnu/release/tern-shell`,
  with line tables (for `addr2line`/`gdb` on a backtrace); the image gets a stripped copy.
  `DEBUG=yes make image` keeps the symbols in the image too (tern-shell and its direct
  dependencies, `DEBUG_GROUP_YES`).
- **Rebuilds:** `scripts/unpack` copies `sources/` into the build directory, and the package's
  stamp hashes every file under `packages/tern/tern-shell/`. Any edit there rebuilds the
  package (from scratch) at the next `build_mt` or `make image`. To force one without an
  edit: `./scripts/clean tern-shell && ./scripts/build_mt tern-shell`.
- **Crates** are fetched from crates.io as the build runs (as LibreELEC's own Rust packages
  do), into the toolchain's `CARGO_HOME` (`toolchain/cargo_home`), and pinned by the
  committed `Cargo.lock`: the build passes `--locked`, so it fails rather than change the
  lock. After changing a dependency, update the lock with the toolchain's cargo (below) and
  commit both files.
- **On this machine** (checks, unit tests), with the toolchain's cargo, run **inside**
  `sources/`: cargo reads `sources/.cargo/config.toml` from the current directory (not from
  `--manifest-path`), and that file sends the output to the gitignored
  `.work/tern-shell-target/`. Run from elsewhere, cargo writes into the Rust build directory
  instead.

  ```bash
  T="$PWD/build.Tern-RPi5.aarch64-13.0-devel/toolchain"
  cd packages/tern/tern-shell/sources
  PATH="$T/bin:$PATH" CARGO_HOME="$T/cargo_home" cargo test --locked
  PATH="$T/bin:$PATH" CARGO_HOME="$T/cargo_home" cargo update   # after changing a dependency
  ```
  The host build of the stub runs too (`.work/tern-shell-target/debug/tern-shell`): it logs
  its start, and stops on Ctrl-C or SIGTERM.
- Release profile (`sources/Cargo.toml`): `opt-level = 3`, `lto = "thin"`,
  `panic = "abort"` (a panic ends the process and systemd restarts it clean, with a core at
  the panic), `debug = "limited"`; `RUSTFLAGS="-C target-cpu=cortex-a76"` from the recipe.
- On the Pi: `journalctl -u tern-shell` (it logs `tern-shell <version> starting`),
  `systemctl status tern-shell`.

## How it starts

- `tern.target` is the default target (`Alias=default.target`, as `kodi.target` was): it
  needs `multi-user.target` and `graphical.target` and wants `tern-shell.service`.
- `tern-shell.service` runs `/usr/bin/tern-shell` as root after udev has settled (the DRM
  card, the HDMI sound cards, the CEC adapters, the HEVC decoder module), `sound.target` and
  `graphical.target`. It doesn't wait for the network. It logs to the journal, restarts on a
  failure after 2 s, and stays stopped after five failures within 10 s.
- `tern-sleep`'s units are ordered around it as they were around Kodi.
- **Booting without it:** add `textmode` to `cmdline.txt` on the SD card's FAT partition. The
  Pi then boots to LibreELEC's `textmode.target`: no `tern-shell`, a root shell on the screen.
- **The screen:** the initramfs draws the splash on the framebuffer console (`ply-image`) and
  leaves it there; systemd then writes the version line (`show-version.service`) over its top
  left. There is no login prompt. Until `tern-shell` takes the display (DRM master), that is
  what stays on the TV: the splash with the version line. While it holds the display the
  console is hidden; when it exits, the console shows again.

## SSH, network, time on this branch

With no settings screen yet, the image is for development:
- **SSH is on by default.** `tern-sshd-defaults.service` copies `/usr/share/services/sshd.conf`
  to `/storage/.cache/services/` when neither `sshd.conf` nor `sshd.disabled` is there, as
  LibreELEC's other `*-defaults` services do. Turning SSH off later means renaming `sshd.conf`
  to `sshd.disabled` (what LibreELEC's settings did), which then stays off.
  - A **fresh flash** comes up with SSH on: `ssh root@tern.local`, password `tern` (public:
    change it with `passwd`, kept in `/storage/.cache/shadow`).
  - An **updated box** keeps what its `/storage` says: SSH on with its own options and
    password where it was on; **off where it was switched off** (`sshd.disabled`). Then add
    `ssh` to `cmdline.txt`, which starts sshd whatever `/storage` says.
- **Wired network:** connman brings Ethernet up with DHCP by itself. Hostname `tern` (the
  kernel default), or `/storage/.cache/hostname` where a box already has one; avahi announces
  `<hostname>.local`. **Time:** `systemd-timesyncd`, with systemd's built-in NTP servers;
  the time zone is UTC unless `/storage/.cache/timezone` says otherwise.
- Wi-Fi, Bluetooth and the Samba server are built as in LibreELEC, with no screen to set them
  up. The Samba server is on unless switched off, with its `Videos` share at
  `/storage/videos`.

## Test media (milestone 0)

Nothing is set up on the Pi by hand. `tern-shell` looks in three places:

| Path | What | How it gets there |
|---|---|---|
| `/storage/videos` | files on the SD card | `scp`, or the Samba share `Videos` |
| `/var/media/<label>` (also `/media`) | USB drives | udevil mounts each one as it is plugged in |
| `/storage/network` | one network share | `TERN_MEDIA_MOUNT` at build time |

- `TERN_MEDIA_MOUNT` in `.libreelec/options`: `nfs://host/export/path` or
  `smb://host/share/path`, letters, digits and `. _ - /` only (no spaces, ports or
  credentials). `make image` then generates `storage-network.mount`: read-only, NFS or CIFS
  (as a guest), mounted once connman reports the network online (it waits up to 30 s),
  wanted by `tern.target` so that `tern-shell` doesn't wait for it. Unset, nothing is
  generated. The build never prints the value.
- On the Pi: `systemctl status storage-network.mount`; if the share was not reachable at
  boot, `systemctl restart storage-network.mount`.
- The kernel has the NFS (v3, v4.x) and CIFS clients built in; `mount.nfs` and `mount.cifs`
  are in the image (`NFS_SUPPORT`, `SAMBA_SUPPORT`).

## Flash a fresh SD card

Flashing erases the card. To keep what is on it, take a full image of it first (`dd` the whole
card to a compressed file; restore it later with Imager's *Use custom*).

### With Raspberry Pi Imager (written for 1.8)

1. Check the download: in `target/`, `sha256sum -c Tern-….img.gz.sha256` prints `OK`.
2. Put the SD card in the computer and start **Raspberry Pi Imager**.
3. **Choose Device** → *Raspberry Pi 5*.
4. **Choose OS** → scroll to the bottom → *Use custom* → pick `Tern-….img.gz` (no need to
   unpack it).
5. **Choose Storage** → the SD card. Check the size, so it isn't another disk.
6. **Next**. When asked *Use OS customisation?* choose **No**. Those settings (user, Wi-Fi,
   SSH key) are for Raspberry Pi OS; Tern ignores them.
7. Confirm that all data on the card will be erased (**Yes**) and authorise with your password.
   Imager writes, then reads the card back to verify it. Wait for *Write Successful*.
8. Take the card out, put it in the Pi (powered off), connect HDMI (the port next to the
   USB-C power) and Ethernet, then power on.

### Command line

`gunzip -c Tern-….img.gz | sudo dd of=/dev/sdX bs=4M conv=fsync status=progress`
(check `/dev/sdX` with `lsblk` first; this erases the card). LibreELEC's USB-SD Creator also
works: *Select file* → the `.img.gz`.

### First boot

1. The Tern splash shows, the storage partition is resized to fill the card, and the Pi reboots
   once by itself, 5 s after the resize (LibreELEC waits 15 s; its error messages keep 15 s
   to be read). This takes a minute or two.
2. Then `tern-shell` starts. There is no first-run wizard: the screen keeps the splash (see
   [How it starts](#how-it-starts)), Ethernet connects by DHCP, SSH is on
   (`ssh root@tern.local`, password `tern`) and the time zone is UTC.

## Update an installed Tern

Copy the `.tar` (or the `.img.gz`) into `/storage/.update/` on the Pi (over SSH/`scp`, or the
Samba `Update` share if the Samba server is on), then reboot. The initramfs applies it.
From this machine, `TERN_HOST=<address> tools/tern/pi.sh update target/<image>.tar` does both
(root with Tern's default password; `pi.sh ssh '<command>'` runs a command there).

- A **LibreELEC** update file is refused on Tern ("is a LibreELEC update, but this system runs
  Tern"). To go back to LibreELEC on purpose, create `/storage/.update/.nocompat` first.
- Tern does not check for updates online; there is no update server.
- A box updated from `master` keeps `/storage` as it is: Kodi's data in `/storage/.kodi` stays
  unused, and `master`'s next update finds it again.
- **Before updating a box to this branch**, check that `/storage/.restore/` is empty and that
  no `/storage/.cache/reset_hard` or `reset_soft` is there: LibreELEC's boot would then pick
  its backup-restore or factory-reset target, which came with the settings add-on and is not
  in this image, and the Pi would not finish booting.

## Moving the current LibreELEC Pi to Tern

Two ways; the user decides and does it:

1. **Fresh flash (clean):** back up first (LibreELEC Settings → System → Backup, or copy
   `/storage`), flash the `.img.gz`.
2. **Update in place (keeps `/storage`):** drop the Tern `.tar` into LibreELEC's
   `/storage/.update/` and reboot. LibreELEC's initramfs only compares hardware, so it accepts
   it. Everything in `/storage` stays; see the checks above.

## Splash screens

- Regenerate after changing the design: `./tools/tern/make-splash.py` (text) or
  `./tools/tern/make-splash.py --source art.png` (the user's 4K artwork, scaled to each size).
  It rewrites `distributions/Tern/splash/splash-*.png`. Then
  `./scripts/clean plymouth-lite && ./scripts/clean linux && make image`. The boot splash sits
  in the kernel's built-in initramfs, and the build doesn't notice changes in the distro's
  `splash/` directory by itself.
- **Try a boot splash without rebuilding:** copy a PNG to the SD card's boot partition as
  `oemsplash.png` (or `oemsplash-<height>.png`). The initramfs prefers it over the built-in one.
