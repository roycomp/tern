# Building, flashing and updating Tern

Tern builds and installs exactly like LibreELEC. Decisions behind this:
[ADR-0008](../decisions/0008-tern-shell-no-kodi.md): no Kodi, Tern's own program `tern-shell`
instead, and [ADR-0009](../decisions/0009-libreelec-as-a-pinned-base.md): the repository holds
only Tern's files and builds with LibreELEC at a pinned commit. Tern's identity is its own
distribution, `distributions/Tern/`: the name, the hostname `tern`, the splash
([Splash screens](#splash-screens)) and an update guard that refuses another distribution's
update ([Update an installed Tern](#update-an-installed-tern)). **The user does all flashing
and updating of the Pi**; nothing here is run against the user's Pi.

## Build

```bash
cd tern
make image                       # the SD card image and the update .tar, in target/
make generic                     # the same without your build-options: nothing personal
make package PKG=tern-shell      # one package and what it needs (scripts/build_mt)
make clean-package PKG=tern-shell
make run CMD="tools/pkgcheck tern-shell"   # any of LibreELEC's scripts or tools
```

`make` calls `tools/tern/libreelec.sh` (`image`, `generic`, `release`, `system`, `noobs`, `build <pkg>`,
`clean <pkg>`, `run <script> [args]`, `prepare`, `status`), which first prepares LibreELEC's
checkout (next section), then runs LibreELEC's script there with `DISTRO=Tern PROJECT=RPi
DEVICE=RPi5 ARCH=aarch64` and `BUILD_DIR`, `SOURCES_DIR`, `TARGET_DIR` set to the repository
root. Never run LibreELEC's scripts in `libreelec/` directly: they would build LibreELEC's
defaults there, and Tern's generated options refuse it.

- Host packages: `make run CMD=scripts/checkdeps`, plus `libcrypt-dev` and `rpcsvc-proto` on
  Ubuntu 26.10 ([overview](../libreelec/overview.md#host-and-ci)); `git` and `rsync`.
- Build directory: `build.Tern-RPi5.aarch64-13.0-devel/`. The first build takes a few hours;
  later builds rebuild only what changed. The first build of `tern-shell` also builds
  LibreELEC's Rust toolchain (`llvm:host`, `rust:host`, `cargo:host`).
- **A source download fails** ("Cannot get … sources"): the package's site may be down and
  LibreELEC's mirror may not have that version yet. Fetch the same file from another official
  location into a scratch folder and check `sha256sum` against the recipe's `PKG_SHA256`. Only
  if it matches, move it to `sources/<pkg>/` and write `<file>.sha256` (the hash) and
  `<file>.url` (where it came from) next to it, then re-run. (`get` trusts the `.sha256` file
  without re-hashing, so never skip the check.)
- **A generic image** (`make generic`): the one a fresh clone builds, from the same build
  directory, so it takes minutes. `build-options` stays where it is and isn't read, and of
  the environment's `TERN_*` only `TERN_UI`, `TERN_AUDIT` and `TERN_AUDIT_BEFORE` count; a
  `~/.libreelec/options`, which LibreELEC reads after Tern's, stops the build. The names end
  in `-generic` (`…-home-generic.img.gz`). In it `/usr/share/tern-shell/` has no `keys.conf`,
  `defaults.conf` or `sources.conf`. Its `.tar` can go on a box that was set up by a personal
  image: the box keeps that image's values as its own. Only not on one that hasn't started yet
  with a version that does so (2026-12-31 on): what it has from its image alone (a key, a share)
  would be gone.
- **Personal images** (private settings preset): put them in the gitignored
  `build-options` at the repository root, never in git or the knowledge base. The build
  reads it in place (see [Options](#options)). An image built with one contains it, so it is
  for its owner only. A change takes effect at the next `make image`. The settings, keys and
  shares are **starting values**: a box keeps them as its own at its first start with them
  ([Settings](../tern-shell/architecture.md#settings)), and a later image's others don't replace
  them: change them on the box, or reset the setting there.
  - `TERN_MEDIA_MOUNT="nfs://host/path smb://host/share/path …"`: the test media
    shares, one or more, separated by spaces: the image's seed of media sources (see
    [Test media](#test-media-milestone-0)).
  - `TERN_AUDIO_LANG="ger,eng"`: the audio languages wanted, earliest first, as the
    program reads them ([settings](../tern-shell/architecture.md#settings-for-the-pi-tests)):
    codes of 2 or 3 letters (or `any`) separated by commas, at most 64 characters; anything
    else stops the build, without printing the value. Set, `tern-shell`'s recipe writes the
    image's settings defaults, `/usr/share/tern-shell/defaults.conf` (mode 644, read-only
    in the image), with the line `player.audio_language=<value>`
    ([settings layers](../tern-shell/architecture.md#settings)); unset, no file, and the
    program has no preference. It is a default, not a fixed value: the Settings page
    still changes it (the box's store is the layer above), whereas `TERN_AUDIO_LANG` in a
    box's `/storage/.config/tern-shell.conf` fixes it. No systemd drop-in is written. Like
    the shares, it is written at install (`post_install`), so it shows in an image, not in
    `install_pkg/`.
  - `TERN_OPENSUBTITLES_KEY="…"`: the app key for "Get more subs…"
    ([ADR-0021](../decisions/0021-subtitles-found-online.md)), written as the next two, as
    `library.opensubtitles_key`. An account there is set on the box only.
  - `TERN_TMDB_KEY="…"` and `TERN_MDBLIST_KEY="…"`: the library's keys for TMDB and
    MDBList ([ADR-0013](../decisions/0013-the-library.md)). Either or both set,
    `tern-shell`'s recipe writes `/usr/share/tern-shell/keys.conf` (mode 600, root's), one
    line for each key set: `library.tmdb_key=<value>`, `library.mdblist_key=<value>`; the
    program takes them as the starting values of those settings. Neither set, no file.
    **An image built with a key is personal: never share it** (the `.img.gz` and the `.tar`
    both carry the key, compressed). Any character may be in a value (quote it as the shell
    needs in the options file), except a control character such as a newline, which stops
    the build. The recipe never prints a value, its length, or a refused value, even with
    `set -x` tracing on (it turns tracing off around them). Written at install
    (`post_install`), like the shares: in an image, not in `install_pkg/`.
  - `TERN_RADARR_URL`, `TERN_SONARR_URL` (`http://host:port`, plus a base path if the
    instance has one) and `TERN_RADARR_KEY`, `TERN_SONARR_KEY`: the user's Radarr and
    Sonarr ([ADR-0015](../decisions/0015-requests-to-radarr-and-sonarr.md)). The URLs go
    into `defaults.conf` as `radarr.url=`/`sonarr.url=` (checked: `http://` or `https://`,
    no space or control character, at most 200; the program checks them again), the keys
    into `keys.conf` as `radarr.api_key=`/`sonarr.api_key=`, like the library's keys. All
    are starting values: the box's Settings › Requests changes them. Never printed.
  - The file moved here from `.libreelec/options` on 2026-12-18; a file left at the old
    place stops the build (`write_options` in `tools/tern/libreelec.sh`) rather than be
    ignored without a word.
- Output in `target/`, named `Tern-RPi5.aarch64-<version>-<front end>` (`-home`, `-text`;
  [The front end](#the-front-end-tern_ui)):
  - `….img.gz` (+ `.sha256`): the **SD card image**, for a fresh install.
  - `….tar` (+ `.sha256`): the **update file**, for an installed system.
  - `….kernel` / `….system`: intermediate files, not needed.

## LibreELEC at a pinned commit

| What | Where |
|---|---|
| The pin: LibreELEC's repository and one commit | `libreelec.pin` (`url=`, `commit=`, a full hash) |
| LibreELEC's tree, checked out at the pin | `libreelec/` (gitignored, made by `make prepare` or any build) |
| Tern's changes to LibreELEC's own files | `patches/libreelec/*.patch`, one per reason |
| The entry point | `tools/tern/libreelec.sh`, behind the root `Makefile` |

Before each command `tools/tern/libreelec.sh`:
1. **Checks out the pin** into `libreelec/` if it isn't there: from this repository's own
   objects when it has the commit (no network), else from the pin's URL (a shallow fetch of
   that one commit). If `libreelec/` is at another commit it says so and moves it to the pin.
   A first fetch that failed or was cut short (a `libreelec/.git` with no commit) is simply
   done again.
2. **Refuses local changes** in `libreelec/` that the patches don't explain: a LibreELEC file
   that is neither at the pin's text nor as the patches make it, a new file outside Tern's
   copied directories, anything staged. Make the change a patch, or undo it
   (`git -C libreelec checkout -- <file>`).
   It also refuses edits in the **copies** of Tern's directories (`libreelec/packages/tern/`,
   `libreelec/distributions/Tern/`, the paths LibreELEC's build errors name): a file changed
   or put there since the last copy (its modification or change time at or after the stamp
   `libreelec/.git/tern-synced`, so `mv` and `cp -p` count), unless equal to Tern's file,
   would be overwritten or deleted by the next copy. It names each file and the real one in
   this repository: make the change there, delete the copy's, run again. A file only in the
   copy and older than the stamp in both times is one Tern has since moved or deleted: the
   copy removes it (`tools/tern/tests/test-libreelec-copies.sh`).
3. **Applies `patches/libreelec/`** in name order to the pinned text of the files they touch,
   writing only files whose result differs: running again changes nothing, and a changed or
   removed patch takes effect at the next run.
4. **Copies `distributions/Tern/` and `packages/tern/`** into `libreelec/` (`rsync --delete
   --checksum`). Copies, not symlinks: LibreELEC finds packages with `find`, which doesn't
   enter symlinked directories. A package's stamp hashes its files' contents and their paths
   relative to LibreELEC's root, not their times, so the copy itself rebuilds nothing, and an
   edit in Tern's directory rebuilds that package at the next build.
5. **Writes `libreelec/.libreelec/options`** (see [Options](#options)).
6. **Keeps the image Tern's:** `scripts/image` names the image and sets `BUILD_ID` from the
   commit of the tree it runs in, and `BUG_REPORT_URL` from its `origin` remote. The entry
   point passes Tern's commit (`CUSTOM_GIT_HASH`, LibreELEC's own switch) and gives the
   checkout Tern's `origin` (LibreELEC's URL is its remote `libreelec`), so both are Tern's
   as before.

`make status` shows the pin, the checkout's commit and the patched files.

### Options

LibreELEC reads, in order: `distributions/Tern/options` (Tern's, which starts from
LibreELEC's distro options), `projects/RPi/options`, `projects/RPi/devices/RPi5/options`, then
`libreelec/.libreelec/options` and `~/.libreelec/options`. The generated
`libreelec/.libreelec/options` reads:
- `distributions/Tern/late-options`: the few values Tern must set over the project's or the
  device's (today: no `dvb-firmware` in `FIRMWARE`);
- then the developer's own `build-options` from Tern's root, in place: never copied,
  never printed (not read by `make generic`).

### The patches

| Patch | Why it is a patch |
|---|---|
| `0001-busybox-init-refuse-another-distributions-update.patch` | The update check runs in the initramfs, whose `/init` is this script: no option or package can change it ([Update an installed Tern](#update-an-installed-tern)). |
| `0002-busybox-fs-resize-reboot-after-5s.patch` | The 15 s is a literal in LibreELEC's script; replacing the whole script from a Tern package would keep a copy that drifts unseen. |
| `0003-linux-no-nfsv2-client.patch` | No NFSv2 in the kernel (`scripts/config --disable CONFIG_NFS_V2` before `oldconfig`), and the kernel build stops if `CONFIG_NFS_V2` is still set after it ([Test media](#test-media-milestone-0)). The kernel config is LibreELEC's, found only in its project and device directories; `distributions/Tern/kernel_options` is LibreELEC's check, which only warns. |
| `0004-ffmpeg-rpi-hevc-decode-queue-on-start-frame-failure.patch` | Adds an FFmpeg patch, `packages/multimedia/ffmpeg/patches/rpi/0002-v4l2_req_hevc-dequeue-the-frame-when-start_frame-fails.patch`, applied after LibreELEC's `rpi/0001-rpi.patch`: when the Pi's V4L2-request HEVC decoder can't get a destination buffer (CMA full), `start_frame` left the frame on its decode queue and every later frame and the decoder's close waited for it forever (the player's decode thread hung). The code is in LibreELEC's RPi FFmpeg patch, and LibreELEC takes a package's patches only from its own `patches/` and the project's, never from a distribution. `0001-rpi.patch` is regenerated by LibreELEC (`tools/ffmpeg/gen-patches.sh`), and its unpack runs `patch` with the default fuzz: at a pin move, check that it applies with none (`patch --fuzz=0 --dry-run`), and drop it once the Raspberry Pi's FFmpeg has the fix. |
| `0005-ffmpeg-rpi-hevc-free-frames-in-flight-at-close.patch` | Adds an FFmpeg patch, `packages/multimedia/ffmpeg/patches/rpi/0003-v4l2_req_media-drop-the-ref-taken-to-wait-for-a-dst-buffer.patch`, applied after 0004's: closing the HEVC decoder kept a reference on every frame still being decoded, so its video memory was never freed, and enough seeks left none for any film until a restart. The code is only in LibreELEC's RPi patch, as for 0004. Test: `tools/tern/tests/test-ffmpeg-hevc-close.sh` (a build tree with ffmpeg unpacked, gcc). |

Each patch starts with its licence lines (GPL-2.0-or-later, the licence of the LibreELEC file
it changes; MIT for 0004 and 0005, the licence of the Raspberry Pi's FFmpeg files their FFmpeg
patches change) and a few lines saying what and why: text before the first `diff --git`, which
`git apply` skips. What needs no patch: the defaults `DISTRO`, `PROJECT`, `DEVICE` and
`ARCH` (passed by the entry point), the default hostname (`tern-system`), the firmware list
(`late-options`).

To change a LibreELEC file: edit it in `libreelec/`, then put
`git -C libreelec diff -- <file>` under a header, as a new numbered patch or in place of the
diff of the patch it belongs to; then `make prepare`. It accepts the edited file because it
now equals what the patches make of the pinned text (and says nothing); while the patch
doesn't yet match the edit, it refuses the edit as a local change. `git diff` shows the file
against the pin, so for a file two patches touch, keep in each patch only its own hunks (the
later one applies after the earlier).

### Moving the pin

1. Choose the commit (LibreELEC's `master`), put its full hash in `libreelec.pin`.
2. `make prepare`: fetches it, moves `libreelec/`, re-applies the patches. A patch that no
   longer applies stops it with its name, leaving `libreelec/` at the new pin's text: make
   the change again there, put `git -C libreelec diff -- <file>` in the patch in place of
   its old diff, and run `make prepare` again (as in "To change a LibreELEC file").
3. Build (`make image`), check the image (`image-inspector`), note the move in the journal.

Only the pin and the patches change. `libreelec/` holds the pinned commit alone (a shallow
fetch); to read what LibreELEC changed between two pins, use a full clone of LibreELEC and
`git log <old>..<new>`.

## What the image is

- `distributions/Tern/options` sets `MEDIACENTER="no"`: no Kodi, no skin, no settings add-on
  (`DISTRO_PKG_SETTINGS=""`). LibreELEC's Kodi recipes stay in its checkout, unbuilt.
- Tern's packages: `tern-shell` (the program, its boot target, SSH on by default, the media
  sources seed), `tern-sleep` (the bootloader's CEC wake), `tern-sources` (the media sources
  as read-only network mounts, see [Test media](#test-media-milestone-0); its checks,
  `python3 -I -B packages/tern/tern-sources/tests/test_tern_sources.py`), `tern-timezone` (the time zone
  set by itself from where the box's public address is: what it sends and how to stop it
  in [the considerations](../considerations.md#time-zone-lookups-2026-12-16); its checks,
  `python3 -I -B packages/tern/tern-timezone/tests/test_tern_timezone.py`), `tern-ssh` (the root
  helper for SSH's choice, [below](#ssh-network-time); its checks,
  `python3 -I -B packages/tern/tern-ssh/tests/test_tern_ssh.py`),
  `tern-clocks` (GPU autosuspend 5 s and a quick CPU clock ramp, see
  [the overview](../libreelec/overview.md#clocks); its checks,
  `sh packages/tern/tern-clocks/tests/test-tern-cpufreq.sh`) and
  `tern-system` (what the settings add-on brought and the boot still needs: the
  backup-restore and factory-reset targets; the default hostname; and a 32 MB journal in
  RAM, see
  [the overview](../libreelec/overview.md#the-journal)). `tern-shell` depends on what Kodi
  used to bring in and the program needs: `ffmpeg`, `libdrm`, `alsa-lib`, plus `v4l-utils`
  (`cec-ctl`, `v4l2-ctl`, `edid-decode`) and `nss-mdns` (`.local` names); for text subtitles
  LibreELEC's `libass` unchanged (pkg-config `libass`, `<ass/ass.h>`; it brings FreeType,
  fontconfig, HarfBuzz and, through HarfBuzz, cairo and pixman; FriBidi is static) and
  Liberation Sans (`/usr/share/fonts/liberation/`, in every image through `corefonts`).
- FFmpeg is built as for Kodi: its recipe keys on the project, not on Kodi. `PROJECT=RPi` adds
  the `rpi` patch set and `--enable-sand`; `GRAPHIC_DRIVERS="vc4"` (`projects/RPi/options`)
  makes `V4L2_SUPPORT=yes`, so `--enable-v4l2_m2m --enable-libdrm`, and `DEVICE=RPi5` adds
  `--enable-libudev --enable-v4l2-request` (the HEVC decoder); `DISPLAYSERVER="no"` adds
  `--enable-libdrm` again. `KODIPLAYER_DRIVER` is read only by Kodi's recipe.
- Not in the image any more (they came with Kodi): Mesa (GLES; only with a GPU front end,
  see [The front end](#the-front-end-tern_ui)), libinput, libxkbcommon, libdisplay-info,
  libcec, curl. Add each as a `tern-shell` dependency when the program needs it.

## tern-shell: build, rebuild, test

| What | Where |
|---|---|
| Recipe | `packages/tern/tern-shell/package.mk` |
| Cargo workspace | `packages/tern/tern-shell/sources/` (`Cargo.toml`, `Cargo.lock`; `core/` the core's crates (its runtime `core/tern-host`) and its text UI, `ui/` the UIs, `tern-shell/` the binary: [ADR-0011](../decisions/0011-core-and-ui-apart.md)) |
| Units | `packages/tern/tern-shell/system.d/` (`tern.target`, `tern-shell.service`, `tern-sshd-defaults.service`) |
| Test settings sample | `packages/tern/tern-shell/config/tern-shell.conf.sample` (see [How it starts](#how-it-starts)) |

- Build only it: `make package PKG=tern-shell`. The binary is
  `build.Tern-RPi5.aarch64-13.0-devel/build/tern-shell-<version>/.aarch64-libreelec-linux-gnu/target/aarch64-libreelec-linux-gnu/release/tern-shell`,
  with line tables (for `addr2line`/`gdb` on a backtrace); the image gets a stripped copy.
  `DEBUG=yes make image` keeps the symbols in the image too (tern-shell and its direct
  dependencies, `DEBUG_GROUP_YES`).
- **Rebuilds:** `scripts/unpack` copies `sources/` into the build directory, and the package's
  stamp hashes every file under `packages/tern/tern-shell/`. Any edit there rebuilds the
  package (from scratch) at the next `make package` or `make image`. To force one without an
  edit: `make clean-package PKG=tern-shell && make package PKG=tern-shell`.
- **Crates (decided 2026-12-12):** fetched from crates.io as the build runs, with `--locked`,
  as LibreELEC's own Rust packages are; not vendored. They go into the toolchain's
  `CARGO_HOME` (`toolchain/cargo_home`). The committed `Cargo.lock` pins each crate's version
  and checksum, and `--locked` makes the build fail rather than change it; so the build needs
  the network the first time a crate is used. After changing a dependency, update the lock
  (`tools/tern/cargo.sh update`) and commit both files.
- **On this machine** (checks, unit tests, fmt, clippy, a build for the Pi without
  LibreELEC's package build): `tools/tern/cargo.sh`, see
  [Cargo for development](#cargo-for-development).
- Release profile (`sources/Cargo.toml`): `opt-level = 3`, `lto = "thin"`,
  `panic = "abort"` (a panic ends the process and systemd restarts it clean, with a core at
  the panic), `debug = "limited"`; `RUSTFLAGS="-C target-cpu=cortex-a76"` from the recipe.
- **The hardware path:** the recipe sets `TERN_HW=1` (`cfg(tern_hw)`: the real DRM, FFmpeg,
  ALSA, CEC and input code, not the host's fakes) and `TERN_SYSROOT` (the toolchain's
  sysroot). The build scripts of `tern-media` and `tern-display` compile their C files
  (`core/*/csrc/`) with LibreELEC's `CC` and `CFLAGS` against the sysroot's FFmpeg, libdrm
  and ALSA headers. The binary (2026-12-12): about 1.1 MB stripped in the image (7.5 MB with
  line tables in the build directory); `NEEDED` libavformat.so.63, libavcodec.so.63,
  libavutil.so.61, libasound.so.2, libdrm.so.2, libgcc_s.so.1, libm.so.6, libc.so.6; no
  RPATH. To check a build: `readelf -d` and `readelf --dyn-syms` (FFmpeg's, libdrm's and
  ALSA's functions among the undefined symbols) on
  `build.Tern-RPi5.aarch64-13.0-devel/install_pkg/tern-shell-<version>/usr/bin/tern-shell`.
- **Linker:** gcc's default, bfd. It prints `'comprehension' seems corrupted` and `could
  not parse subsection` (or `bad subsection length`) for each FFmpeg, ALSA and libdrm library
  it reads, as a `linker stderr` warning: LibreELEC links those libraries with gold, which
  leaves their `.ARM.attributes` sections in a form bfd can't parse. Harmless: the link
  succeeds and the binary is right. Gold for the Rust link (`-C link-arg=-fuse-ld=gold`)
  silences it but rustc then warns that gold is deprecated and has known bugs with Rust, and
  the binary gets the same unparsable section (`strip` then complains of it): not used.
- **Paths in the binaries:** `make_target` passes `--remap-path-prefix` for `$HOME`, the
  build directory, the package's build directory and the cargo home, so no path of the build
  machine is in the binary (`strings tern-shell | grep -c -E 'home/[a-z]+/|Developer'` is 0).
  Source paths read `core/<crate>/src/...` for Tern's crates, `/build/build/rust-<version>/library/...`
  for the Rust library (panic locations), and `ui/home/src/...` for the front end; the "/home/"
  that `strings` still finds is that front end's name, not a home directory.
- On the Pi: `journalctl -u tern-shell` (it logs `tern-shell <version> starting`),
  `systemctl status tern-shell`. Each line names the part that wrote it: `tern-shell:` the
  core's runtime (`tern-shell: screen:` its screen thread), the front end its own name
  (`text-ui:`), the devices theirs (`tern-input:`, `display:`, `media:`, `player:`).

## The front end (TERN_UI)

`TERN_UI` names the front end `tern-shell` is built with
([ADR-0011](../decisions/0011-core-and-ui-apart.md), point 5;
[ADR-0012](../decisions/0012-gpu-prerequisites.md)); nothing is chosen at run time. Set it in
the environment (`TERN_UI=text make image`) or in the gitignored `build-options`, which
wins over the environment. Unset or empty, it is `home`: a plain `make image` builds Tern
with its Home UI, and `TERN_UI=text make image` the minimal one (until 2026-12-22 the
default was `text`). Any other value stops the build (`TERN_UI: text, spike, probe or
home`). A change rebuilds `tern-shell` (its `PKG_STAMP`). Every image's and update's name
ends in its front end, then `-audit` and `-generic` where they apply.

```
make image                  # Home
TERN_UI=text make image     # the core's text UI, no Mesa
```

| `TERN_UI` | What the image gets |
|---|---|
| `text` | The core's text UI. No Mesa: not built, not installed. No `/usr/share/tern-shell/tern-ui`. `-text` at the end of the image's and the update's names. |
| `spike` | As `text`, plus the GPU test program (ADR-0012, point 6): `/usr/bin/tern-gpu-spike` (crate `sources/ui/tern-gpu-spike`; it links only libc and loads Mesa's libEGL, libGLESv2 and libgbm at run time), its unit `tern-gpu-spike.service` (enabled, `tern.target.wants`), LibreELEC's `mesa`, `/usr/share/tern-shell/tern-ui` (`TERN_UI=spike`), and `-spike` at the end of the image's and the update's names. |
| `probe` | As `text` (the text `tern-shell` is the one `tern-shell.service` runs), plus `tern-shell` built a second time with the GPU probe front end (`--no-default-features --features probe`, crate `sources/ui/probe`), `/usr/bin/tern-shell-probe`, its unit `tern-gpu-probe.service` (enabled, `tern.target.wants`), LibreELEC's `mesa`, `/usr/share/tern-shell/tern-ui` (`TERN_UI=probe`), and `-probe` at the end of the names. |
| `home` (default) | `tern-shell` with Home (crate `sources/ui/home`, the GPU front end) as its only front end (`--no-default-features --features home`): no text UI in the image. `/usr/bin/tern-shell` loads Mesa's libEGL and libGLESv2 at run time (it links neither). LibreELEC's `mesa`, the drop-in `tern-shell.service.d/home.conf` (Mesa's shader cache), `/usr/share/tern-shell/tern-ui` (`TERN_UI=home`), and `-home` at the end of the names. No spike or probe unit. |

- **Mesa** is LibreELEC's recipe, unchanged, a dependency of `tern-shell` only for a GPU
  front end. Tern sets no option for it: `projects/RPi/options` already has
  `OPENGLES="mesa"`, `DISPLAYSERVER="no"`, `GRAPHIC_DRIVERS="vc4"`, which give Gallium
  `v3d,vc4`, EGL (platforms `surfaceless`, `drm`), GBM and GLES 2/3.1, with no GLX, glvnd,
  LLVM, X11, Wayland or Vulkan. In the image: `/usr/lib/libEGL.so.1`, `libGLESv2.so.2`,
  `libgbm.so.1`, `libgallium-26.3.2.so` (the drivers), `/usr/lib/gbm/dri_gbm.so`,
  `/usr/share/drirc.d/`: 16.3 MB unpacked, about 3.0 MB in the compressed system image
  (Mesa 26.3.2). Their own libraries (libdrm, expat, zlib, zstd, libstdc++) are in every
  image already. Building it took about a minute here (ccache warm).
- **`tern-gpu-spike.service`** runs the spike once per boot (`Type=oneshot`,
  `RemainAfterExit=yes`), after udev has settled and before `tern-shell.service`, which waits
  for it to end but doesn't need it: a failure or the timeout (`TimeoutStartSec=180`, then
  SIGTERM and SIGKILL 5 s later) never keeps `tern-shell` from starting. Its output is in
  the journal: `journalctl -t tern-gpu-spike`. Nothing under `/storage`: `HOME`,
  `XDG_CACHE_HOME` and Mesa's shader cache (`MESA_SHADER_CACHE_DIR`) are in
  `/run/tern-gpu-spike` (tmpfs). Root (DRM master), only the DRM devices
  (`DevicePolicy=closed`, `DeviceAllow=char-drm rw`), no network (`PrivateNetwork=yes`).
- **`tern-gpu-probe.service`** runs `tern-shell-probe` once per boot the same way, before
  `tern-shell.service` and ordered as it is (so it reaches the shares' automounts as playback
  does), with its environment file `/storage/.config/tern-shell.conf`, then the optional
  `/storage/.config/tern-gpu-probe.conf` (`TERN_PROBE_FILE=<video>`: that file, no walk of the
  places). Exit 3 (the front end ended) counts as success, no restart, `TimeoutStartSec=300`;
  a failure or the timeout never keeps `tern-shell` from starting. Mesa's cache in
  `/run/tern-gpu-probe`; no sandbox (it is `tern-shell`). Its lines: `journalctl -t
  tern-gpu-probe`, or `journalctl -b -o cat | grep gpu-probe:`.
- **`tern-shell.service.d/home.conf`** (only in a `home` image, from `system.d.opt/`): sets
  `MESA_SHADER_CACHE_DIR=/storage/.cache/tern-shell` for `tern-shell.service`, so Mesa keeps
  its compiled shaders (`mesa_shader_cache*/` in it, made by Mesa) on the box's own
  partition across boots and compiles them at the first start only; never on a share. The
  text image's unit is unchanged. A factory reset or a restore clears it with the rest of
  `/storage/.cache`.
- **Which front end an image has:** `/usr/share/tern-shell/tern-ui` in it (`TERN_UI=<value>`)
  for anything but `text`, absent in a text image; and the file names in `target/`
  (`Tern-RPi5.aarch64-…-home.img.gz`, `…-text.tar`, …; LibreELEC's `IMAGE_SUFFIX`, set by
  the generated `libreelec/.libreelec/options`). `/etc/os-release` is the same for all. A
  `target/` name without a suffix is a text image built before 2026-12-22.
- **Another GPU UI** is one more case arm in `tern-shell`'s `package.mk`, as `home`: its
  `tern-shell` feature in `PKG_TERN_FEATURES` (or its own binaries in `PKG_TERN_BINS`),
  `mesa` in `PKG_DEPENDS_TARGET`; and its name in the check of the
  generated `libreelec/.libreelec/options` (`write_options` in `tools/tern/libreelec.sh`),
  where an unknown value stops every command with the message above (LibreELEC plans a
  build reading each `package.mk` with its output hidden). Only those binaries are built
  (`cargo build --package …`), so a UI crate that links Mesa is never built for a text
  image.

## The audit tool (TERN_AUDIT)

`TERN_AUDIT=yes` (environment or `build-options`; unset or `no` by default) adds Home's
measuring tool to a `home` image, to measure the UI's speed and pixel identity on the Pi 5's own
GPU (V3D). Only with `TERN_UI=home` (the default): with another front end, or a value other than `yes` or
`no`, every command stops with a message (`write_options` in `tools/tern/libreelec.sh`, and
the package's `die`). A change rebuilds `tern-shell` (its `PKG_STAMP`).

```
TERN_AUDIT=yes make image
```

- **What it adds:** `tern-shell` is built once more, `cargo test --release --no-run --lib
  --package tern-home-ui` for the target (same `RUSTFLAGS`: target CPU and path remapping,
  same release profile, `--locked`, same libraries), and the test binary of
  `sources/ui/home/src/audit.rs` (the fake core is its dev-dependency, so it exists only
  there) is installed stripped as `/usr/bin/tern-home-audit` (0755). Nothing starts it: no unit,
  no link; run it by hand over SSH, by test name (the audit's own doc, `audit.rs`: `counts`,
  `timings`, `compare`, `pixels::lock`). It draws offscreen and prints to stdout; it
  writes no file itself, but Mesa keeps its compiled shaders in `/storage/.cache` unless
  `MESA_SHADER_CACHE_DISABLE=true`. Without the option the package and image are as before.
- **Running it** (`audit::timings`: ms by scenario and pass; `audit::compare`: the shipped way of
  drawing against a candidate on that GPU, its times and the pixels that differ):

  ```
  MESA_SHADER_CACHE_DISABLE=true \
    /usr/bin/tern-home-audit audit::timings --exact --ignored --nocapture --test-threads=1
  MESA_SHADER_CACHE_DISABLE=true AUDIT_CANDIDATE=parts \
    /usr/bin/tern-home-audit audit::compare --exact --ignored --nocapture --test-threads=1
  ```
- **Before and after on the Pi:** `TERN_AUDIT_BEFORE=<absolute path>` adds an earlier commit's
  tool as `/usr/bin/tern-home-audit-before`. Build that tool first, with `TERN_AUDIT=yes` in a
  worktree of the commit (`BUILD_DIR` and `SOURCES_DIR` the main checkout's), and take it from
  the package's `install_pkg` directory.
- **Recognising such an image:** `-home-audit` at the end of the image's and the update's
  names, and `TERN_AUDIT=yes` as a second line of `/usr/share/tern-shell/tern-ui` (`/etc/os-release`
  is the same as for any Tern image). Such an image is for measuring, not for daily use.
- **Checks:** its `NEEDED` libraries are a subset of `tern-shell`'s (only libc, libgcc_s, libm;
  it links no FFmpeg, libdrm or ALSA); no path of the build machine (the same `--remap-path-prefix`); the update gate
  accepts the extra file (it checks the permissions of every file and the libraries of its
  list of programs; the audit tool is not on it).

## Cargo for development

One command for the developers, whatever the layout of LibreELEC's scripts:
`tools/tern/cargo.sh`. It runs the build tree's toolchain
(`build.Tern-RPi5.aarch64-*/toolchain/`, or `TERN_BUILD_DIR`) inside
`packages/tern/tern-shell/sources/`, so that
`sources/.cargo/config.toml` sends the output to the gitignored `.work/tern-shell-target/`. It
needs `rust:host` and `cargo:host` built (the first build of `tern-shell` does it); it runs
none of LibreELEC's scripts.

| Command | What |
|---|---|
| `tools/tern/cargo.sh test --locked` | unit tests on this machine (x86_64); also `check`, `build`, `run`, `doc`, `tree`, `update` (after changing a dependency), `fetch`, `metadata` |
| `tools/tern/cargo.sh fmt --check` | rustfmt (`fmt` alone rewrites the files) |
| `tools/tern/cargo.sh clippy --locked --all-targets` | clippy, for this machine |
| `tools/tern/cargo.sh target-check --locked` | for the Pi: also `target-build` (`--release` as the image) and `target-clippy`; output in `.work/tern-shell-target/aarch64-libreelec-linux-gnu/` |
| `tools/tern/cargo.sh target-bindgen header.h [args] [-- clang args]` | bindings from the sysroot's headers (`bindgen` for this machine's); run from anywhere |
| `tools/tern/cargo.sh env` | the build tree, cargo, rustc and directories it uses |

- **For the Pi** (`target-*`): the target `aarch64-libreelec-linux-gnu`, the cross linker from
  the toolchain's `cargo_home/config.toml`, `RUSTFLAGS="-C target-cpu=cortex-a76"`,
  `TERN_HW=1` and `TERN_SYSROOT` (as the recipe), the toolchain's `pkg-config` pointed at
  the sysroot
  (`PKG_CONFIG_LIBDIR`, `PKG_CONFIG_SYSROOT_DIR`, as `setup_pkg_config_target`), and `CC`,
  `CFLAGS` for C code built by a `-sys` crate. FFmpeg (`libavcodec` …), `libdrm` and ALSA
  (`alsa`) are found and linked from the sysroot, so code that uses them is compiled and
  linked without LibreELEC's package build. The binary can't run here (no qemu-user): copy it
  to the Pi, or run the tests that need no device on this machine.
- **On this machine** the C libraries are the host's: it has no FFmpeg, libdrm or ALSA
  development files, so crates that link them build only with `target-*`. Keep the logic in
  crates that link no C library (`tern-core`), and test it with `test`.
- **fmt and clippy:** LibreELEC's `rust:host` build makes `rustfmt`, `cargo-fmt`,
  `clippy-driver`, `cargo-clippy` and `rust-analyzer` for its own compiler
  (`build/rust-*/build/x86_64-unknown-linux-gnu/stage2-tools-bin/`) but installs only
  `rustc`, `rustdoc` and `cargo`. The first `fmt` or `clippy` copies them into the gitignored
  `.work/rust-tools/bin/` (with `lib/` pointing at the toolchain's), after checking that they
  link this toolchain's `librustc_driver`. After a Rust update, delete `.work/rust-tools/`.
  `rust-analyzer` is there too, for an editor.
- **bindgen:** the toolchain has `libclang.so` (from `llvm:host`). It doesn't find clang's own
  headers by itself (`'limits.h' file not found`), so `cargo.sh` sets `LIBCLANG_PATH` and
  `BINDGEN_EXTRA_CLANG_ARGS=-resource-dir=<toolchain>/lib/clang/<version>`, and for the Pi
  also the target and the sysroot (`BINDGEN_EXTRA_CLANG_ARGS_aarch64_libreelec_linux_gnu`). A
  crate that runs bindgen in its build script then works with `target-*`; the `tern-shell`
  recipe would need the same variables. The `bindgen` command is LibreELEC's
  `bindgen-cli:host` (0.73.2), built into `toolchain/bin/` on its own in half a minute
  (nothing else rebuilt): `tools/tern/cargo.sh target-bindgen header.h --allowlist-function
  '…' -- -I…` makes bindings from the sysroot's headers, to commit; `bindgen` for this
  machine.
- **Crates** come from crates.io, as for the image (below).

## How it starts

- `tern.target` is the default target (`Alias=default.target`, as `kodi.target` was): it
  needs `multi-user.target` and `graphical.target` and wants `tern-shell.service`.
- `tern-shell.service` runs `/usr/bin/tern-shell` as root after udev has settled (the DRM
  card, the HDMI sound cards, the CEC adapters, the HEVC decoder module) and `sound.target`.
  It doesn't wait for the network, Samba, a media source or `graphical.target`. It logs
  to the journal and restarts on a failure after 2 s.
  **Capabilities:** its bounding set is `CAP_DAC_OVERRIDE CAP_DAC_READ_SEARCH` and nothing
  is ambient; it is root but not `CAP_SYS_ADMIN`, so it can't mount, load modules, or change
  the system's administration. It needs neither for the display (the first opener of the DRM
  card is its master; the kernel asks `CAP_SYS_ADMIN` only of `drmSetMaster` on an fd that
  never was master), the DMA heaps, CEC, evdev or i2c (root owns the nodes); the two it
  keeps let it read files of other owners on shares and in `/storage`, and root's shadow file
  (mode 000) through `tern-ssh`. If the journal says `drmSetMaster failed` at start, another
  program held the display: that is the one case that would want `CAP_SYS_ADMIN` back.
- **Test settings on the box:** the program reads its settings (`TERN_*`, listed in
  [the architecture](../tern-shell/architecture.md#settings-for-the-pi-tests)) from the
  environment at start. The unit reads `/storage/.config/tern-shell.conf` if it is there
  (`EnvironmentFile=-`, one `NAME=value` per line): set a value there over SSH, then
  `systemctl restart tern-shell`; no rebuild. `/storage/.config/tern-shell.conf.sample`
  (from `/usr/config/`, renewed at every boot by LibreELEC's `userconfig-setup`) says how.
  The program logs every value it read. For a run by hand (`systemctl stop tern-shell`
  first): `set -a; . /storage/.config/tern-shell.conf; set +a; tern-shell --probe`.
- **A crash loop stops:** a sixth start within 5 minutes is refused
  (`StartLimitIntervalSec=300`, `StartLimitBurst=5` in `[Unit]`), so a program that crashes
  within about a minute of each start runs five times, then the unit stays failed. The box
  stays up and reachable: SSH, the network and the rest of `tern.target` don't depend on it,
  and the TV keeps the splash with the version line. On the Pi: `systemctl status tern-shell`
  (`start-limit-hit`), `journalctl -u tern-shell`; to try again,
  `systemctl reset-failed tern-shell && systemctl start tern-shell`. Manual restarts count
  too: after a sixth `systemctl restart` within 5 minutes, `reset-failed` first.
- `tern-sleep`'s units are ordered around it as they were around Kodi:
  `tern-cec-wake-sleep.service` (rarely runs) comes after what `tern-shell` waits for and
  before it, so that it doesn't make `tern-shell` wait for anything more.
- **Suspend (ADR-0024):** `tern-shell` runs `systemctl suspend`. `tern-sleep`'s
  `/usr/lib/systemd/sleep.conf.d/10-tern.conf` allows suspend to RAM only (`SuspendState=mem`,
  `MemorySleepMode=deep`; systemd's own list falls back to suspend-to-idle, which the TV can't
  wake). The services stay as they are over a sleep: `tern-wireguard` sees the wake and
  connects anew (its docstring), the shares are soft mounts and answer `EIO` until the network
  is back. No sleep hook runs: LibreELEC's `system-sleep.serial` scripts and a user's
  `/storage/.config/sleep.d` are run by Kodi's hook only, which Tern doesn't ship.
- **Booting without it:** add `textmode` to `cmdline.txt` on the SD card's FAT partition. The
  Pi then boots to LibreELEC's `textmode.target`: no `tern-shell`, a root shell on the screen.
- **The screen:** the initramfs draws the splash on the framebuffer console (`ply-image`) and
  leaves it there; systemd then writes the version line (`show-version.service`) over its top
  left. There is no login prompt. Until `tern-shell` takes the display (DRM master), that is
  what stays on the TV: the splash with the version line. While it holds the display the
  console is hidden; when it exits, the console shows again.
- **Nothing else holds its devices** (checked 2026-12-12): no getty (`LOCAL_LOGIN="no"`), no
  Mesa or other DRM client (fbcon is the kernel's, not a master); PulseAudio loads no ALSA
  module, so the HDMI PCMs are free; no eventlircd (X11 only), and `lircd` runs only with a
  `/storage/.config/lircd.conf` (`/dev/lirc0`); `tern-cec-wake` only reads the CEC adapters'
  addresses. The program grabs the keyboards, so keys don't reach tty1. ALSA:
  `hdmi:CARD=vc4hdmi0,DEV=0` is alsa-lib's `pcm/hdmi.conf` over `cards/vc4-hdmi.conf` (both in
  the image), on the kernel's card `vc4hdmi0`, whose PCM buffer LibreELEC's udev rule
  preallocates (1280 KB, enough for 160 ms of 8-channel 192 kHz).

## SSH, network, time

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
- **`tern-ssh`** (package `packages/tern/tern-ssh`, ADR-0017 point 4) is the root helper the
  program runs (`tern-shell` is root) to switch SSH and change root's password. It is
  called directly, one command per run, not through a file and a `.path` unit, because the
  new password must arrive on standard input and never sit in a file or on a command line.
  The interface is in the header of `/usr/bin/tern-ssh`:
  - `tern-ssh status`: prints `ssh=on|off`, `password=default|changed` and, where the image
    has the file server, `sharing=ready|password-needed` ([File sharing](#file-sharing)) (exit
    0; the second line is `password=unknown` and the exit code 1 when the shadow file has no
    root entry, or the image has no default-password file). `on` means
    `/storage/.cache/services/sshd.conf` exists. `default` means root's hash is the one of
    Tern's public default password (`/usr/share/tern-ssh/default-password`, mode 0600) made
    with the hash's own salt (busybox `cryptpw -m <method> -S <salt>`, the text on standard
    input): the image's own hash cannot be compared, every build salts it anew and the box
    keeps its root line across updates. `package.mk` installs that file (in `post_install`,
    tracing off) only when the build's `ROOT_PASSWORD` is the public `tern` of
    `distributions/Tern/options`; a private `ROOT_PASSWORD` installs nothing, so `status`
    says `unknown`.
  - `tern-ssh enable` / `disable`: copy the image's `sshd.conf` in (remove `sshd.disabled`)
    and start `sshd.service`, or rename `sshd.conf` to `sshd.disabled` (which
    `tern-sshd-defaults.service` honours) and stop it. Print `ok`; exit 1 on failure.
  - `tern-ssh set-password`: the new password on standard input only, one line (8 to 128
    bytes, no control character, no newline but the last); only its salted hash goes into
    root's line of `/storage/.cache/shadow` (renamed over the file, mode 000), and file
    sharing's hash is set in the same step. Prints `ok`;
    exit 3 with `tern-ssh: refused: too-short|too-long|bad-character` on stderr and
    nothing changed. Exit 2 is a wrong command line.
  - busybox in this build has `cryptpw` (SHA-512) and `passwd` but not `chpasswd`
    (`CONFIG_CHPASSWD` is off in LibreELEC's `busybox-target.conf`), hence `cryptpw`. The
    hash lives in `/storage/.cache/shadow`, which LibreELEC's `usercache-setup` keeps
    across updates (it only re-merges root's line), so a changed password survives them.
  - A `ssh` word on the kernel command line starts sshd whatever `sshd.conf` says (see
    above); `tern-ssh` knows nothing of it.
- **Wired network:** connman brings Ethernet up with DHCP by itself. Hostname `tern`
  (`DISTRO_HOSTNAME`, set by `tern-system` just before LibreELEC's `network-base.service`; the
  kernel's default is `Tern`), or `/storage/.cache/hostname` where a box has one; avahi announces
  `<hostname>.local`. **Time:** `systemd-timesyncd`, with systemd's built-in NTP servers;
  the time zone is UTC unless `/storage/.cache/timezone` says otherwise.
- **Wait for the network at boot: on by default** (`tern-network-wait.service`, in
  `tern-sources`). It ends as soon as connman has a connection with an address (state
  `ready` or `online`; no internet check), after 10 s at most; nothing of Tern's waits for
  it, never `tern-shell`. It is `Before=network-online.target`, so Samba's units and
  `ledfix`, which LibreELEC orders after that, wait too, and with them `multi-user.target`
  (up to 10 s later on a box with no network). It waits once in a boot. The media shares'
  mounts have their own wait, below. **Off** (both): create `/storage/.config/tern-no-network-wait`
  (read at the next boot).
- **Shares after boot.** The shares' mounts come after `tern-share-wait.service` (the same wait,
  30 s at most, before nothing else, so Samba and `multi-user.target` don't wait for it). Then
  `tern-sources-warm.service` (`tern-sources warm`: 6 rounds, 5 s apart, 90 s in all, failures
  only logged, nothing waits for it, no dependency of anything) mounts the shares that a
  slower network left unmounted, so they are there when the program tries them again (its first
  retry of a place that couldn't be listed is 60 s). `tern-sources` makes each source's folder
  under `/storage/network` before its automount starts and records the name in
  `/storage/.cache/tern-sources/created`; when a source is removed, that folder is removed too,
  but only if it is on the record, nothing is mounted there and it is empty (a folder Tern
  didn't make, or one with anything in it, stays).
- Wi-Fi and Bluetooth are built as in LibreELEC, with no screen to set them up.

## File sharing

LibreELEC's Samba server is on unless switched off (`/storage/.cache/services/samba.disabled`),
with **SSH's login and no other**
([ADR-0025](../decisions/0025-file-sharing-with-the-ssh-login.md)): user `root`, the password
SSH takes (`tern` until changed). Nothing is open to a guest, the list of shares included, and
that holds whether SSH is on or off.

- **Shares:** `Update` (`/storage/.update`), `Videos` (`/storage/videos`), `Configfiles`
  (`/storage/.config`, which holds the keys), `Logfiles`, `Backup`, and one for each USB drive.
  All writable. The names are announced over mDNS, WSD and NetBIOS as before.
- **On the wire:** SMB2 or later, signing required, encryption where the client can. A client
  that only speaks SMB1, or that only connects as a guest, can't connect.
- **How it is held:** `tern-ssh` installs a drop-in for `smbd.service` whose `--option`s
  override every `smb.conf`, per share too. LibreELEC's `samba-config` still writes guest
  shares (its `SAMBA_SECURE="false"`, in every box's `/storage/.cache/services/samba.conf`); it
  has no effect, nor do `SAMBA_USERNAME` and `SAMBA_PASSWORD`, nor `SAMBA_MINPROTOCOL="SMB1"`.
- **An owner's own `/storage/.config/samba.conf`** (LibreELEC's way; start from
  `samba.conf.sample`) still decides which shares there are, their names, paths and whether
  they are read-only. It can't open one to guests, change the login or weaken the wire settings.
- **The password** is set for both at once by Tern's change (Settings, the phone's page, the
  wizard: `tern-ssh set-password`). File sharing keeps its own hash (the NT hash) in
  `/storage/.cache/tern-ssh/smbpasswd`. **Nobody can log in to the shares** (`tern-ssh status`:
  `sharing=password-needed`) on a box whose password was changed before file sharing had one,
  or by hand with `passwd` over SSH, until it is set once with Tern's change; after `passwd`,
  `tern-samba-login.path` closes the shares by itself. An updated box still on `tern` needs
  nothing.
- **A private `ROOT_PASSWORD`:** file sharing takes it on a freshly flashed box (the image
  carries its NT hash, mode 0600) and keeps it over updates; a box from before needs it set
  once.
- **Tern's `smb.conf`** is `distributions/Tern/packages/samba/config/smb.conf`, in place of
  LibreELEC's. After changing it, `make clean-package PKG=samba`: the build doesn't notice a
  distribution's package files by itself. The same once in a build directory from before it.
- Tests: `python3 -I -B packages/tern/tern-ssh/tests/test_tern_ssh.py`, and
  `packages/tern/tern-ssh/tests/e2e/run.sh` (a real `smbd` and `smbclient` in a rootless
  podman container).

## Test media (milestone 0)

Nothing is set up on the Pi by hand. `tern-shell` looks in three places:

| Path | What | How it gets there |
|---|---|---|
| `/storage/videos` | files on the SD card | `scp`, or the [file share](#file-sharing) `Videos` |
| `/var/media/<label>` (also `/media`) | USB drives | udevil mounts each one as it is plugged in |
| `/storage/network/<name>` | network shares, one folder each | the media sources: `/storage/.config/tern-sources.conf`, else the image's seed (`TERN_MEDIA_MOUNT` at build time) |

- **The media sources** are data on the box (ADR-0014): `tern-sources` (package
  `packages/tern/tern-sources`) reads the list, checks every entry strictly and writes one
  read-only automount and mount unit per source into `/run/systemd/system` (gone at each
  boot, rewritten at the next), at boot and whenever the list or the passwords change
  (`tern-sources.service`, started again by `tern-sources.path` and
  `tern-sources-secrets.path`, a file each: one unit watching both loses changes of the list
  while there is no passwords' file); no reboot is needed. The
  list is `/storage/.config/tern-sources.conf` when that file exists (even empty), else
  the image's seed `/usr/share/tern-shell/sources.conf`; the passwords are in
  `/storage/.config/tern-sources.secrets` (mode 600). Both are INI, one `[name]` section
  per source (the tool's docstring has the whole format):

  ```ini
  [films]
  type=nfs
  host=nas.example
  path=/srv/films

  [box-sets]
  type=smb
  host=files.example
  path=media/box-sets
  user=me
  ```

  ```ini
  [box-sets]
  password=...
  ```

  `name` is the folder under `/storage/network/` (1 to 48 letters, digits, `_`, `.`, `-`,
  not starting with `.` or `-`); `type` is `nfs` or `smb`; `host` a DNS name or an IPv4
  address (an IPv6 address too, for `nfs`); `path` the export (`nfs`) or the share and the
  path in it (`smb`), letters, digits and `. _ - / + @ = ~`, no empty, `.` or `..`
  component; `user` (`smb` only) leaves guest access; nothing holds a space, a comma or a
  control character. An invalid entry is skipped and why is in `/run/tern-sources/errors`
  (`name<TAB>reason`, replaced at each run, mode 644; never a password); the rest is
  unaffected. An SMB source with a `user` reads its credentials from
  `/run/tern-sources/<name>.cred` (mode 600, written from the two files, removed with the
  source). To edit them by hand: change `/storage/.config/tern-sources.conf` (copy the seed
  to start from it) and `systemctl status tern-sources.service` shows the run (a run that
  changes nothing prints nothing); `tern-shell`'s Settings does the same.
- **`TERN_MEDIA_MOUNT`** in `build-options`: one or more URLs separated by spaces, each
  `nfs://host/path` or `smb://host/share/path`, letters, digits and `. _ - /` only
  (no commas, ports or credentials; the host starts with a letter or digit). It writes the
  seed, one source per URL: `<name>` being the URL's last path component, `type`, `host`
  and `path` (`/path` for `nfs`, `share/path` for `smb`; an SMB share has no user, so a
  guest). One share works the same way as several. A name must not start with `.` or `-`
  (so no `.` or `..`, and no trailing `/`), is 48 characters at most, two URLs must not end
  in the same name, and no path has an empty, `.` or `..` component. Anything else, in any
  URL, stops the build and no seed is written. The build never prints the value. Unset, the
  image has no seed (and no source until the user adds one).
- **The layout:** `/storage/network` is always a local directory on the data partition
  (`tmpfiles.d/tern-shell.conf`; empty with no source), holding one automount point per
  source. The program shows it as "Network share", one folder per source. For example
  `TERN_MEDIA_MOUNT="nfs://nas.example/srv/films smb://files.example/media/box-sets"`:

  | Folder | Units (`systemd-escape --path` of the folder) | `What=` |
  |---|---|---|
  | `/storage/network/films` | `storage-network-films.automount`, `.mount` | `nas.example:/srv/films` |
  | `/storage/network/box-sets` | `storage-network-box\x2dsets.automount`, `.mount` | `//files.example/media/box-sets` |

  Each `.automount` is started by `tern-sources` (it is not enabled: the units are in
  `/run`); each `.mount` is started only by its automount. A `-` in a name is `\x2d` in
  the unit's file name, as systemd requires (quote it in a shell:
  `systemctl status 'storage-network-box\x2dsets.mount'`). A source whose entry changes
  (other host, path, type or credentials) or goes is stopped (the mount, then the
  automount) and its units are removed; a changed one is written and started again.
- **An NFS server's sub-exports:** an NFSv3 client doesn't cross from one export into
  another below it: those folders show empty. Name each export as its own URL. `mount.nfs`
  tries NFSv4 first and falls back to v3 when the server has no such v4 path ("No such file
  or directory"), one round trip more; the version is not pinned. When the v3 attempt then
  fails too, `mount.nfs` reports v4's error, so "No such file or directory" in the journal
  may be v3's failure in disguise.
- **NFS: never below v3** (the user, 2026-12-12). The version is negotiated, so a server
  that offers v4 gets v4; the units carry no `vers=` (pinning one would rule out the other).
  `mount.nfs` (nfs-utils) falls back to v3 only, never to v2; and the kernel is built
  without its NFSv2 client, neither built in nor as a module
  (`patches/libreelec/0003-linux-no-nfsv2-client.patch`), so no
  option, `/etc/nfsmount.conf` or NFS boot can mount v2 either: a v2-only server fails to
  mount. The kernel build stops if `CONFIG_NFS_V2` is ever set;
  `packages/tern/tern-shell/tests/test-media-mount.sh` checks that the NFS units
  have no version option and that the linux recipe carries the patch. On the Pi: `nfsstat -m` or
  `grep nfs /proc/mounts` shows `vers=4.x` or `vers=3`.
- A source taken out of the list leaves its empty folder in `/storage/network` (a local
  directory, no longer a mount point) until it is removed by hand (`rmdir`); a mount still
  in use is not forced off (the stop is logged and `tern-sources.service` fails).
- **Tern never writes to a network share** (`CLAUDE.md`). The options are fixed in
  one place, `base_options()` and `options_for()` in `tern-sources`, with no build option,
  variable or setting that changes them; the tool refuses to write a unit if they ever
  lack `ro` first or hold `rw` (`tests/test_tern_sources.py` proves it, and
  `test-media-mount.sh` that every unit built from a seed is read-only):

  | Option | Why |
  |---|---|
  | `ro` | read-only mount and superblock: the kernel refuses every write, create, remove, rename and attribute change with `EROFS` before anything reaches the server; a bind mount or bind remount of it stays read-only (only `mount -o remount,rw` by root, by hand, could change that) |
  | `nosuid,nodev,noexec` | nothing on the share is set-uid, a device or executable |
  | `noatime` | no access times (NFS inodes never update them anyway) |
  | `soft` | a server that stops answering returns an error instead of blocking for ever |
  | NFS `timeo=50,retrans=1` | sent at 0 and 5 s, `EIO` at 10 s; the TCP connection is also dropped after 10 s unanswered |
  | NFS `nolock` | locks stay on the box: no lockd or statd, nothing talks to the server's lock manager (the image has no `rpc.statd`; an NFSv3 mount without `nolock` fails) |
  | NFS `retry=0` | `mount.nfs` tries once per access, not for 2 minutes |
  | CIFS `guest` or `credentials=/run/tern-sources/<name>.cred`, `nobrl,echo_interval=2` | no credentials (guest) unless the source has a user; no byte-range locks sent; a silent server is dropped after about 7 s |

  What a client mounted so still sends: NFS lookups, getattr, access, readdir(plus), read,
  readlink and, for NFSv4, OPEN without create, CLOSE and lease renewals (client state, not
  files), NFSv3 also MOUNT and UMOUNT to mountd (the server notes the client in its own
  list); never write, create, remove, rename, setattr or commit. CIFS: negotiate, session,
  tree connect, create (opening existing files for reading), query, read, close, echo.
  The server may still update access times on its own disks as it reads, by its own
  settings.
  A drop-in in `/storage/.config/system.d/` written by hand as root could still change the
  options: nothing of Tern's does.
- **Mounted on first access**, not at boot: the boot and `tern-shell` never wait for the
  server, and every access while it isn't mounted tries again (no start limit). A mount
  comes after `tern-share-wait.service` (the [wait above](#ssh-network-time), 30 s at most), so
  an access in the first seconds of a boot blocks until the box has an address instead of
  failing. While the
  server is down:

  | Case | What the program sees |
  |---|---|
  | not mounted yet (down at boot, or unmounted after 10 minutes unused) | opening `/storage/network/<name>` triggers that share's mount (listing `/storage/network` doesn't); it fails at once if the host refuses or is unreachable, after at most 10 s (`TimeoutSec`) if it is silent: `ENODEV` ("No such device") |
  | mounted, server gone | each call that needs the server fails with `EIO` after 10 s (NFSv3, and NFSv4 once the TCP connection drops; CIFS after about 7 s, then up to 10 s more per call while it reconnects) |
  | mounted, NFSv4, host up but its NFS server hung | no timeout: the kernel waits on a live NFSv4 connection; the program's own 10 s listing deadline answers |

  A healthy server that is slow (a NAS spinning its disks up) can fail the first access; the
  next one works.
- No `ReadOnlyPaths=` for the shares in `tern-shell.service`: setting up the unit's
  namespace opens each path it is given, which triggers an automount, so a share that is
  down would hold up and then fail the program's start; and a share mounted after the start
  comes in with its own mount's flags, so it would not be covered. The `ro` mount is the
  guarantee.
- USB drives (`/var/media`) stay as udevil mounts them: writable, `nosuid,noexec,nodev,
  noatime`. They are not network shares.
- Test with made-up hosts: `python3 -I -B packages/tern/tern-sources/tests/test_tern_sources.py`
  (the tool, in a temporary tree with a fake `systemctl`) and
  `packages/tern/tern-shell/tests/test-media-mount.sh` (the seed `TERN_MEDIA_MOUNT` writes,
  then `tern-sources` run on it; needs `libreelec/`; checks the unit names against
  `systemd-escape` and runs `systemd-analyze verify` on the units, when the host has them).
- On the Pi: `systemctl list-units 'storage-network*'`, `cat /run/tern-sources/errors`, `grep /storage/network /proc/mounts`
  (shows the options and the NFS version in effect).
- The kernel has the NFS (v3, v4.x) and CIFS clients built in; `mount.nfs` (nfs-utils) and
  `mount.cifs` are in the image (`NFS_SUPPORT`, `SAMBA_SUPPORT`); systemd calls util-linux's
  `mount`, which runs them.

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
[file share](#file-sharing) `Update`), then reboot. The initramfs applies it.
From this machine, `TERN_HOST=<address> tools/tern/pi.sh update target/<image>.tar` does both
(root with Tern's default password; `pi.sh ssh '<command>'` runs a command there), **behind the
pre-install gate** ([ADR-0019](../decisions/0019-update-gate.md)):

- `pi.sh gate <file.tar>` runs the gate alone: it reads the box (md5 of `/flash/kernel.img` and
  `/flash/SYSTEM`, `/storage/.update/`, free space, and once `cat /flash/SYSTEM` for the
  running system's file list, cached in `~/.cache/tern/known-good/<SYSTEM md5>/`) and writes
  nothing there. `pi.sh update` runs it and copies only if every check passes. The checks
  (`tools/tern/update-gate.py`): tar sha256, KERNEL/SYSTEM md5; SYSTEM readable; permissions
  (no owner-only file outside the allow-list `usr/cache/shadow`, `usr/share/tern-shell/keys.conf`,
  `usr/share/tern-ssh/default-password` and `default-nt-hash`; dirs and `/usr/bin`, `/usr/lib`, `/etc` readable and
  runnable; set-id only busybox and dbus's helper); the 61 paths and units of boot, SSH, connman,
  dbus and `tern-shell`; every ELF's libraries; sshd's config, host-key path, root's hash,
  users and groups; Tern, `RPi5.aarch64`; against the running system: nothing removed or
  changed in `etc`, `usr/sbin`, `usr/bin`, `usr/lib/systemd` and the SSH/network directories
  (a deliberate removal: a line in `tools/tern/update-gate.allow`), same distribution, arch,
  users; the initramfs in KERNEL (cpio, `init`, Tern's distribution check); KERNEL **identical
  to the running one**.
- Exit status of the gate: 1 is a failed check, 2 a damaged package or kernel (no override).
  `pi.sh update --force` shows the failures and asks for a phrase typed on the terminal, never
  from a script; it can't override a status 2. A new kernel (the pin moved) is a failure that
  only `--force` passes.
- The copy goes to `/storage/.update/.<name>.part`, its sha256 is checked on the box, then it
  is renamed and the box rebooted. Then `pi.sh` waits (15 min, `TERN_UPDATE_TIMEOUT`) for the
  new `VERSION` on SSH and `tern-shell` active, prints `OK` and records the image as
  known-good; else exit 3 (no SSH), 4 (old version answers), 5 (tern-shell not active), 6 (no reboot).
- `pi.sh update --later <file.tar>` (2026-12-30) does the same up to the rename and stops there:
  no reboot, for a box in use; it installs at the user's next restart. The copy is held to
  5 MB/s, since a film may be playing. Nothing waits for that restart or records the image as
  known-good: check the box after it. Until then the gate refuses another update (`.update/`
  isn't empty).
- Tests: `python3 -I -B tools/tern/tests/test_update_gate.py` (about a minute; crafted bad
  images from the newest `.tar` in `target/`: umask 077, no sshd, no connman unit, damaged
  package, changed kernel; and `pi.sh` against a fake `ssh`/`scp`).
- A **LibreELEC** update file is refused on Tern ("is a LibreELEC update, but this system runs
  Tern"). To go back to LibreELEC on purpose, create `/storage/.update/.nocompat` first.
- Tern does not check for updates online; there is no update server.
- A box updated from a system with Kodi (LibreELEC, say) keeps `/storage` as it is: Kodi's
  data in `/storage/.kodi` stays unused, and an update back to such a system finds it again.
- **Backup restore and factory reset** work as in LibreELEC: a backup `.tar` in
  `/storage/.restore/`, or `/storage/.cache/reset_hard` or `reset_soft`, makes the next boot
  restore or reset, then reboot. The targets, units and scripts came with the settings add-on;
  `tern-system` installs LibreELEC's own, taken from the pinned checkout at build time. With
  no settings screen, only a file put there by hand starts them. Keep `/storage/.restore/`
  free of anything but a backup: LibreELEC's boot picks the restore target for **any** file
  there, and its restore script then fails on a non-archive, doesn't remove it, and reboots
  into the same restore again, with no SSH (LibreELEC's behaviour too).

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
  `make clean-package PKG="plymouth-lite linux" && make image`. The boot splash sits
  in the kernel's built-in initramfs, and the build doesn't notice changes in the distro's
  `splash/` directory by itself.
- **Try a boot splash without rebuilding:** copy a PNG to the SD card's boot partition as
  `oemsplash.png` (or `oemsplash-<height>.png`). The initramfs prefers it over the built-in one.
