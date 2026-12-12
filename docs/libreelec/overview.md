# LibreELEC build system: how it works and where Tern ties in

Surveyed 2026-12-07 on LE `master` (LE 13.0 devel, Kodi 22 "Piers"). Line numbers drift with
upstream; search for the names if they have moved. See also `AGENTS.md` and
`packages/README.md`.

On `study/replacing-kodi` LibreELEC is not in Tern's repository (ADR-0009): the paths below
(`scripts/`, `config/`, `packages/`, `projects/`, `AGENTS.md`) are in the checkout
`libreelec/`, at the commit in `libreelec.pin`, which `make prepare` or any build creates.
Tern's `distributions/Tern/` and `packages/tern/` are copied into it at each build, and
LibreELEC's own files change only through `patches/libreelec/`
([build.md](../workflows/build.md#libreelec-at-a-pinned-commit)).

## Build flow

`scripts/build_mt <pkg>` (`make package PKG=<pkg>` at Tern's root) resolves dependencies
(`scripts/genbuildplan.py`). For each package it runs **get → unpack → build → install**.
Images come from `scripts/image` (`make image`), which Tern only runs when the user asks.

### Fetching sources: `scripts/get`

The URL picks the handler (`scripts/get:24-53`):

| `PKG_URL` | Handler | Notes |
|---|---|---|
| `git://…` or `….git` | `get_git` | `PKG_VERSION` must be a full sha. No checksum, no mirror. Vars: `PKG_GIT_CLONE_BRANCH/DEPTH/SINGLE`. |
| `file://…` | `get_file` | Nothing is fetched; `scripts/extract` tar-copies the tree, excluding `.git`/`.svn` (`PKG_TAR_COPY_OPTS`). |
| anything else | `get_archive` | curl, checked against `PKG_SHA256`, falls back to `sources.libreelec.tv/mirror`. Stored as `sources/<pkg>/<pkg>-<ver>.tar.gz` plus `.url`/`.sha256`. |

The distro allows only `archive`: `GET_HANDLER_SUPPORT="archive"` in
`distributions/LibreELEC/options:51`. Tern's Kodi local mode adds `file` in `.libreelec/options`.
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

**Not covered:** external source trees, options files, distro-tier override files, and
`projects/*/kodi/*.xml`. After changing those, run `./scripts/clean <pkg>`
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
change files of a package it depends on (on `master`, `tern-kodi-config` merges into Kodi's
`appliance.xml` this way), and that change is redone on every image build.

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

| Want | Where | Conflict risk vs upstream |
|---|---|---|
| Replace a package | `projects/RPi/devices/RPi5/packages/<pkg>/` (wins over `projects/RPi/packages/`, wins over `packages/`) | low (new files) |
| Add patches | `projects/RPi/devices/RPi5/patches/<pkg>/` | low |
| Files in the image | `projects/RPi/devices/RPi5/filesystem/` (applied after all packages; `*.service` files are auto-enabled) | low |
| Kodi defaults | `projects/RPi/devices/RPi5/kodi/{guisettings,sources,advancedsettings}.xml`; `appliance.xml` already exists there | low / medium |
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

## Kodi in LE

- **Recipe:** `packages/mediacenter/kodi/package.mk`. Tern pins its fork here
  ([ADR-0001](../decisions/0001-kodi-source.md)).
- **Patches applied on RPi5:** 31 in total, about 1 300 changed lines.
  - Generic: 1001-1016, 9501, 9901, 9902. 9902 (`HEADERS_ONLY`) is required by `kodi:host`.
  - `cec-framework/0001`.
  - `projects/RPi/patches/kodi/0001-0011`: DRMPRIME drop control, filters, deinterlace,
    timestamps; about 1 070 lines.
  - Branding patches: 1001 (RSS feed), 1013 (LE repo official), 1014 (Estuary settings tile →
    `service.libreelec.settings`).
- **Default config, via `xml_merge.py`** (`package.mk:412-431`): package → `projects/RPi/kodi/` →
  `projects/RPi/devices/RPi5/kodi/`.
  - `guisettings.xml` and `sources.xml` → `/usr/share/kodi/config/`, copied to userdata on first
    boot only (`scripts/kodi-config`).
  - `advancedsettings.xml` → `/usr/share/kodi/system/`.
  - `appliance.xml` (+ `appliance-gbm.xml`) → `/usr/share/kodi/system/settings/`.
  - The merge can't delete elements and has no distro layer. Editing these files requires
    `./scripts/clean kodi` and a full Kodi rebuild.
- **`appliance.xml`** is Kodi's native lever for a simpler UI. Kodi loads it last. Syntax:
  `<settings version="1"><section id=…><category id=…><group id=…><setting id=…>`, with
  `<visible>`, `<default>`, `<enable>`, `<level>`, `<constraints>`, `<dependencies>`. The
  section/category/group IDs must match Kodi's `system/settings/*.xml`. Hiding a setting doesn't
  reset a value the user already saved. `lookandfeel.skin` `<default>` sets the default skin;
  `SKIN_DEFAULT` doesn't any more.
- **Versioning:** LE bumps Kodi with one commit changing `PKG_VERSION`/`PKG_SHA256` (sha or tag on
  `Piers`); patch refreshes ride in the same commit. Binary add-ons are bumped separately
  (`tools/mkpkg/update_binary-addons`, tags like `22.3.24-Piers`).

## Add-ons in the image

- **Binary add-ons** (`packages/mediacenter/kodi-binary-addons/`, 177 packages:
  inputstream/pvr/game/vfs/…) build against `kodi:host`. On RPi5 LibreELEC puts only `peripheral.joystick`
  (`PKG_IS_ADDON="embedded"`, `JOYSTICK_SUPPORT`) in the image; Tern sets
  `JOYSTICK_SUPPORT="no"`, so it has none. The rest are zips for LE's
  repo (`https://addons.libreelec.tv/12.80.8/ARMv8/aarch64`).
- **Putting any package into the image:** `ADDITIONAL_PACKAGES`. Binary add-ons install into
  `/usr/lib/kodi/addons` and `/usr/share/kodi/addons` by themselves.
- **Pure-Python add-ons:** no helper exists. Template:
  `packages/addons/script/driverselect/package.mk` (manual toolchain, `makeinstall_target`
  copies to `${INSTALL}/usr/share/kodi/addons/<id>`). `packages/addons/*` packages normally
  assemble files only inside `addon()` for repo zips, which is useless for the image.
- **Registration:** `/usr/share/kodi/system/addon-manifest.xml` (xmlstarlet block
  `kodi/package.mk:446-456`).
  - `<addon>id</addon>` makes it required: always enabled, can't be removed, and Kodi won't
    start without it.
  - `<addon optional="true">id</addon>` enables it on first discovery.
  - Anything on disk but not in the manifest is added **disabled**.
- Python modules can also live in system site-packages, with a stub add-on (Kodi's
  `script.module.pil` and `pycryptodome` model).
- Repo updates install into `/storage/.kodi/addons` and override image copies.
  `repository.libreelec.tv` is baked in and made "official" by patch 1013.

## Identity, services, updates

- **`DISTRONAME`** drives os-release, `/etc/issue`, image names, the default hostname (kernel
  config placeholder), initramfs messages and settings add-on strings.
- **Still hard-coded:**
  - `packages/network/samba/config/smb.conf` (`server string`; override via distro tier)
  - `samba/default.d/samba.conf` (default login)
  - `wsdd2.service` vendor
  - `repository.libreelec.tv`, patches 1001/1013/1014, the `service.libreelec.settings` ID
  - `paste.libreelec.tv`
  - Internal names to leave alone: `aarch64-libreelec-linux-gnu`, `/run/libreelec`
- **Settings add-on:** `service.libreelec.settings`, an external repo tarball
  (`packages/mediacenter/LibreELEC-settings`, `DISTRO_PKG_SETTINGS`). It contains the
  network/services UI and the **online update logic** (`update.libreelec.tv`, `releases.json`).
- **Updates:** initramfs `check_update` (`packages/sysutils/busybox/scripts/init`) applies
  `/storage/.update/*.tar|*.img.gz`.
  - The compatibility check compares only `DISTRO_ARCH`, so LE and Tern images would
    cross-install.
  - `/dev/.update_disabled` turns online updates off.
- **Services:**
  - systemd preset "disable all"; packages call `enable_service` in `post_install`.
  - Runtime toggles are files in `/storage/.cache/services/` (`<svc>.conf` / `<svc>.disabled`),
    written by the settings add-on.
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

## RPi5 specifics

```
projects/RPi/options, bootloader/canupdate.sh, filesystem/, kodi/, packages/, patches/kodi/
projects/RPi/devices/RPi5/{options, config/{config.txt,distroconfig*.txt}, kodi/appliance.xml,
                           linux/linux.aarch64.conf}
```
- No RPi5 `patches/`, `packages/` or `filesystem/` directories exist yet, so they are free for
  Tern.
- Boot files are copied, not generated. `cmdline.txt` is written by `scripts/mkimage`.
- EEPROM: `packages/tools/rpi-eeprom`.

## Host and CI

- Host: Ubuntu 26.10. Build tools are missing until `./scripts/checkdeps` has been run (needs
  sudo). `config/options:72` aborts without gcc.
- **Also needed on Ubuntu 26.10**, not checked by `checkdeps`, because newer `libc6-dev` no
  longer depends on them (found 2026-12-08):
  - `libcrypt-dev`: without it `heimdal:host` fails to link (`undefined reference to 'crypt'`).
  - `rpcsvc-proto` (`rpcgen`): without it `nfs-utils:target` fails to configure
    (`Please install rpcgen`). Only needed for the full image, not for `build_mt kodi`.
- There are no GitHub workflows. `tools/docker/` has build containers if CI is wanted later.
