# LibreELEC build system: how it works and where Tern ties in

Surveyed 2026-12-07 on LibreELEC 13.0 devel, the commit Tern first pinned; line numbers drift
with each new pin, so search for the names if they have moved. See also LibreELEC's
`AGENTS.md` and `packages/README.md`.

LibreELEC is not in Tern's repository (ADR-0009): the paths below
(`scripts/`, `config/`, `packages/`, `projects/`, `AGENTS.md`) are in the checkout
`libreelec/`, at the commit in `libreelec.pin`, which `make prepare` or any build creates.
Tern's `distributions/Tern/` and `packages/tern/` are copied into it at each build, and
LibreELEC's own files change only through `patches/libreelec/`
([build.md](../workflows/build.md#libreelec-at-a-pinned-commit)).

## Build flow

`scripts/build_mt <pkg>` (`make package PKG=<pkg>` at Tern's root) resolves dependencies
(`scripts/genbuildplan.py`). For each package it runs **get → unpack → build → install**.
Images come from `scripts/image` (`make image`).

### Fetching sources: `scripts/get`

The URL picks the handler (`scripts/get:24-53`):

| `PKG_URL` | Handler | Notes |
|---|---|---|
| `git://…` or `….git` | `get_git` | `PKG_VERSION` must be a full sha. No checksum, no mirror. Vars: `PKG_GIT_CLONE_BRANCH/DEPTH/SINGLE`. |
| `file://…` | `get_file` | Nothing is fetched; `scripts/extract` tar-copies the tree, excluding `.git`/`.svn` (`PKG_TAR_COPY_OPTS`). |
| anything else | `get_archive` | curl, checked against `PKG_SHA256`, falls back to `sources.libreelec.tv/mirror`. Stored as `sources/<pkg>/<pkg>-<ver>.tar.gz` plus `.url`/`.sha256`. |

The distro allows only `archive`: `GET_HANDLER_SUPPORT="archive"` in
`distributions/LibreELEC/options:51`, which Tern's options start from.
`get_archive` reuses a cached tarball if its `.sha256` matches, even if the URL changed.

### Unpack and patch: `scripts/unpack`

- Extracts to `build.<DISTRO>-<DEVICE>.<ARCH>-<VER>/build/<pkg>-<ver>/`, stripping the archive's
  top directory. **Every re-unpack wipes that directory.**
- `${PKG_DIR}/sources/` is overlaid onto the source if present.
- Patch order:
  1. `${PKG_DIR}/patches/*.patch`
  2. `PKG_PATCH_DIRS` subdirectories
  3. `projects/<PROJECT>/patches/<pkg>/`
  4. `projects/<PROJECT>/devices/<DEVICE>/patches/<pkg>/` (applied last)
- Binary or rename patches go through `git apply`; the rest through `patch -p1`.
  `PKG_SKIP_PATCHES=yes` turns patching off (undocumented).

### Rebuild detection: stamps

`calculate_stamp` (`config/functions:1176`) hashes the package dir, the project/device patch
dirs, `PKG_NEED_UNPACK` and `PKG_STAMP`. A changed hash triggers clean, re-unpack and rebuild.

**Not covered:** external source trees, options files and distro-tier override files. After
changing those, run `./scripts/clean <pkg>`
(`make clean-package PKG=<pkg>`). The hash covers file contents and paths relative to the
LibreELEC root, not times, so copying Tern's directories into the checkout rebuilds nothing.
`scripts/clean <pkg>` removes the build dir and stamps (not the sysroot or ccache).

ccache wraps the cross compiler, but `CCACHE_BASEDIR` is unset, so hits need a stable build-dir
path (that is, a stable `PKG_VERSION`). The cache lives inside each build directory
(`${BUILD}/.ccache`), so a new `DISTRO`, device or version starts cold.

### Image assembly

`make image` (`scripts/image mkimage`) wipes the image root (`${INSTALL}`) and all install
stamps, then installs every package in dependency order by tar-copying its `install_pkg`
directory and running its `post_install` against the image root. A later package can therefore
change files of a package it depends on, and that change is redone on every image build.

## Options layering (`config/options`)

1. `distributions/<DISTRO>/version` and `options`. **Loaded first, so lowest priority.**
2. `projects/RPi/options`
3. `projects/RPi/devices/RPi5/options`
4. `config/arch.aarch64`
5. `${ROOT}/.libreelec/options`, then `~/.libreelec/options` (both gitignored; last wins). In
   Tern's layout `libreelec/.libreelec/options` is written by `tools/tern/libreelec.sh`: it
   reads `distributions/Tern/late-options` (Tern's overrides of project or device values),
   then the developer's own `.libreelec/options` from Tern's root, in place.

`PKG_*` variables are reset before each `package.mk` is sourced, so overrides need other names.
`DISTRO`, `PROJECT`, `DEVICE` and `ARCH` come from the environment. **In Tern
`tools/tern/libreelec.sh` sets them to `Tern`, `RPi`, `RPi5` and `aarch64`**, with
`BUILD_DIR`, `SOURCES_DIR` and `TARGET_DIR` (`config/path`) at Tern's root, so `make image`
there builds Tern.

Effective RPi5 values (selection):
- `KERNEL_TARGET=Image`, `TARGET_CPU=cortex-a76`
- `DISPLAYSERVER=no` (GBM), `GRAPHIC_DRIVERS=vc4`, `OPENGLES=mesa`
- `CEC_FRAMEWORK_SUPPORT=yes`, `ADDON_PROJECT=ARMv8`
- `ADDITIONAL_PACKAGES="bcm2835-utils dtc"`

Distro defaults keep most features on: PulseAudio, Bluetooth, Samba server, Avahi, AirPlay, NFS,
WireGuard/OpenVPN, joystick, remote support. SSH is off by default.

### Override points

| Want | Where | Risk at a new pin |
|---|---|---|
| Replace a package | `projects/RPi/devices/RPi5/packages/<pkg>/` (wins over `projects/RPi/packages/`, wins over `packages/`) | low (new files) |
| Add patches | `projects/RPi/devices/RPi5/patches/<pkg>/` | low |
| Files in the image | `projects/RPi/devices/RPi5/filesystem/` (applied after all packages; `*.service` files are auto-enabled) | low |
| Identity | `distributions/Tern/` (`version` and `options` required; selected with `DISTRO`) | none, but distro options can't beat project or device values |
| New packages | `packages/<anything>/<pkg>/` (Tern uses `packages/tern/`); add to the image with `ADDITIONAL_PACKAGES` | none (new files) |
| Values the project or device sets | `distributions/Tern/late-options` (read after them, see above) | none |
| Kernel options | none outside LibreELEC: the config is found only in the project's and device's `linux/` directories, and `distributions/<distro>/kernel_options` is a check that warns; so a patch to `packages/linux/package.mk` (Tern's `0003`, no NFSv2) | the patch may stop applying at a new pin |
| LibreELEC's own files | a patch in `patches/libreelec/`, one per reason, saying why | the patch may stop applying at a new pin |

`find_file_path` search order: device package → device → project package → project → distro
package → distro → `PKG_DIR`. Distro-tier copies therefore work for splash images, `smb.conf`,
busybox configs, etc., but not for files RPi5 already provides (`config.txt`, `distroconfig.txt`).

There is **no distro tier for packages or patches**: packages are found only in `packages/`,
`projects/<PROJECT>/packages/` and `projects/<PROJECT>/devices/<DEVICE>/packages/`, and patches
only in the package's `patches/` and the project/device `patches/<pkg>/` directories.

## Kodi and its add-ons

Not built: `MEDIACENTER="no"` (ADR-0008) leaves out LibreELEC's Kodi recipe
(`packages/mediacenter/kodi/`), its patches and its add-ons (on RPi5 LibreELEC embeds only
`peripheral.joystick`), and `DISTRO_PKG_SETTINGS=""` the settings add-on. Their files stay
in the checkout, untouched.

## Identity, services, updates

- **`DISTRONAME`** drives os-release, `/etc/issue`, image names, the default hostname (kernel
  config placeholder), initramfs messages and settings add-on strings.
- **Still hard-coded:**
  - `packages/network/samba/config/smb.conf` (`server string`; override via distro tier)
  - `samba/default.d/samba.conf` (default login)
  - `wsdd2.service` vendor
  - `paste.libreelec.tv`
  - Internal names to leave alone: `aarch64-libreelec-linux-gnu`, `/run/libreelec`
- **Settings add-on:** `service.libreelec.settings` (`packages/mediacenter/LibreELEC-settings`,
  `DISTRO_PKG_SETTINGS`), a Kodi add-on with the network and services screens and the online
  update logic. Tern doesn't build it (`DISTRO_PKG_SETTINGS=""`); `tern-system` installs the
  backup-restore and factory-reset targets it brought, which the boot still needs.
- **Updates:** initramfs `check_update` (`packages/sysutils/busybox/scripts/init`) applies
  `/storage/.update/*.tar|*.img.gz`. LibreELEC's compatibility check compares only
  `DISTRO_ARCH`, so LibreELEC and Tern images would cross-install; Tern's patch `0001` adds
  a check of the distribution's ID.
- **Services:**
  - systemd preset "disable all"; packages call `enable_service` in `post_install`.
  - Runtime toggles are files in `/storage/.cache/services/` (`<svc>.conf` / `<svc>.disabled`),
    written by the settings add-on; in Tern, `tern-sshd-defaults.service` writes SSH's.
  - First boot seeds `/storage/.config` from `/usr/config` and `/storage/.cache` from
    `/usr/cache`, without overwriting.
  - To ship a service off but available: add `/usr/cache/services/<svc>.disabled`.
  - Build-time removal: the feature flags (`SAMBA_SERVER`, `BLUETOOTH_SUPPORT`, `AVAHI_DAEMON`,
    `REMOTE_SUPPORT`, …).

### The journal

- LibreELEC's `journald.conf` (`packages/sysutils/systemd/package.mk`,
  `post_makeinstall_target`): `RuntimeMaxUse=2M`, `RuntimeMaxFileSize=128K`,
  `SystemMaxUse=10M`, `Compress=no`, `SplitMode=none`. `Storage` is left at `auto`, so the
  journal is in RAM
  (`/run/log/journal`, on the `/run` tmpfs of 20 % of RAM) unless `var-log.mount` binds
  `/storage/.cache/log` to `/var/log` (`debugging` on the command line,
  `/storage/.cache/debug.libreelec`, or the settings add-on's
  `/storage/.cache/journald.conf.d/00_settings.conf`): then it is on the SD card.
- `/usr/lib/systemd/journald.conf.d` is a link to `/storage/.cache/journald.conf.d`; drop-ins
  from all directories are read in file-name order, the later winning.
- **Tern** (`tern-system`, `/etc/systemd/journald.conf.d/00-tern.conf`): `RuntimeMaxUse=32M`,
  still in RAM. 2 MB lasted about 20 s of a noisy playback (200 lines/s, about 500 bytes an
  entry) and lost the whole boot's log. 32 MB holds a boot (1 to 2 MB) and many hours at a
  normal rate (about 1.8 MB an hour at one line a second), or about 5 minutes of that noise;
  it is about 3 % of the 1 GB Pi 5's RAM and 16 % of its `/run`, taken only as the journal
  fills. The files keep LibreELEC's size: its 128K is below journald's minimum, so they are
  512 KB, 64 of them (journald keeps at most 100, `RuntimeMaxFiles`). The name sorts before
  `00_settings.conf`, so a box's own settings there still win.
  On the Pi: `journalctl --disk-usage`, `systemd-analyze cat-config systemd/journald.conf`.

### Clocks

`tern-clocks` (`packages/tern/tern-clocks/`) changes two defaults for a smooth GPU UI, which
draws only while something moves, so each key press after a pause starts from an idle box.
Neither can hold up the boot, SSH, the network or `tern-shell`.

- **GPU: v3d's autosuspend delay 50 ms -> 5000 ms.** The driver sets 50 ms
  (`v3d_drv.c`, `pm_runtime_set_autosuspend_delay`); the GPU then powers off between key
  presses, and the next submit resumes it inside the ioctl on the UI thread (two firmware
  calls; the clock goes 500 -> 960 MHz, the firmware clock is `maximize`). The udev rule
  `70-tern-v3d.rules` writes `power/autosuspend_delay_ms` on `add` and `bind` of a platform
  device whose `DRIVER` is `v3d`, so the order of boot does not matter and no address is
  named. 5 s covers the pauses of normal navigating (reading a row, a slow press) and still
  lets the GPU and its 960 MHz clock go within 5 s of the box being left alone. A failed
  write is a udev log line only.
- **CPU: ondemand `sampling_rate` 100000 -> 10000 us, `up_threshold` 50 -> 25.**
  `tern-cpufreq.service` (oneshot, `After=cpufreq.service`, `ExecStart=-`, never fails)
  runs `/usr/bin/tern-cpufreq`, which writes the two values after LibreELEC's `cpufreq`
  script wrote its own; with another governor it does nothing. Kept from LibreELEC:
  `sampling_down_factor` 50, `io_is_busy` 1. What the kernel (6.18, `HZ=300`) does with them
  (`drivers/cpufreq/cpufreq_ondemand.c`, `cpufreq_governor.c`):
  - a sample is taken from the scheduler's hook (a tick, or a task waking) once
    `sampling_rate` has passed since the last; the smallest accepted value is two ticks,
    6666 us. Load is the busiest CPU's busy share of the window since the last sample;
  - above `up_threshold` the clock goes straight to the maximum (2.4 GHz); otherwise it is set
    in proportion to the load (1.5 GHz at 0 %), at once;
  - after a rise from below the maximum the next sample is `sampling_rate x
    sampling_down_factor` away: the clock stays up 50 x 10 ms = **0.5 s** after a burst
    (5 s before), then is lowered to what that window's load asks for;
  - the first sample after an idle stretch sees mostly idle time (or re-uses the last
    window's load), so the rise comes with the second, one `sampling_rate` later: about
    **10 to 20 ms** after work starts (100 to 200 ms before, six to twelve frames);
  - a UI frame costs about 2 ms of CPU (more with a picture upload): 20 % of a 10 ms
    window, so with `up_threshold` 50 a frame never raised the clock (and the old 100 ms
    window averaged it away); at 25 % the heavier frames do, and the clock stays in
    proportion between. Background work of 2.5 ms in 10 ms raises it too, for 0.5 s (nice
    load counts, `ignore_nice_load` is 0).
  Cost: samples are taken only while a CPU runs something, at most 100 a second instead of 10;
  each is a few microseconds. No power measurement exists; the clock is at 2.4 GHz only
  during and 0.5 s after real work. `performance` (2.4 GHz always) was not chosen: it pins
  the voltage and clock for an idle box too; it is a question for the user.
  On the Pi (read-only): `cat /sys/devices/system/cpu/cpufreq/ondemand/{sampling_rate,up_threshold,sampling_down_factor}`;
  `systemctl status tern-cpufreq`; `cat /sys/devices/platform/axi/1002000000.gpu/power/autosuspend_delay_ms`
  (5000; `ls -d /sys/devices/platform/*/*.gpu` finds the device).

## RPi5 specifics

```
projects/RPi/options, bootloader/canupdate.sh, filesystem/, kodi/, packages/, patches/kodi/
projects/RPi/devices/RPi5/{options, config/{config.txt,distroconfig*.txt}, kodi/appliance.xml,
                           linux/linux.aarch64.conf}
```
- No RPi5 `patches/`, `packages/` or `filesystem/` directories existed at the survey; Tern
  changes LibreELEC's files only through `patches/libreelec/` (ADR-0009).
- Boot files are copied, not generated. `cmdline.txt` is written by `scripts/mkimage`.
- EEPROM: `packages/tools/rpi-eeprom`.

## Host and CI

- Host: Ubuntu 26.10. Build tools are missing until `./scripts/checkdeps` has been run (needs
  sudo). `config/options:72` aborts without gcc.
- **Also needed on Ubuntu 26.10**, not checked by `checkdeps`, because newer `libc6-dev` no
  longer depends on them (found 2026-12-08):
  - `libcrypt-dev`: without it `heimdal:host` fails to link (`undefined reference to 'crypt'`).
  - `rpcsvc-proto` (`rpcgen`): without it `nfs-utils:target` fails to configure
    (`Please install rpcgen`). Only needed for the full image.
- There are no GitHub workflows. `tools/docker/` has build containers if CI is wanted later.
