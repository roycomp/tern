# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# keep PKG_VERSION in step with sources/Cargo.toml
PKG_NAME="tern-shell"
PKG_VERSION="0.1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
# systemd: installed first, so that tern.target replaces its default.target.
# ffmpeg (with the Pi's patches and V4L2 request decoder), libdrm and alsa-lib: what the
# program plays with; without Kodi nothing else puts them in the image.
# v4l-utils: cec-ctl, v4l2-ctl and edid-decode, for debugging.
# nss-mdns: .local host names and LibreELEC's nsswitch.conf, which came with Kodi.
# libass (with freetype, fontconfig, fribidi, harfbuzz): text subtitles.
# liberation-fonts-ttf (also in every image through corefonts): the subtitles' font.
PKG_DEPENDS_TARGET="toolchain cargo:host systemd ffmpeg libdrm alsa-lib v4l-utils nss-mdns libass sqlite liberation-fonts-ttf"
PKG_LONGDESC="Tern's own program, in place of Kodi: the display, input, CEC and audio."
PKG_TOOLCHAIN="manual"

# The front end the program is built with (docs/decisions/0011-core-and-ui-apart.md,
# point 5; docs/workflows/build.md, "The front end"): TERN_UI, from the environment or the
# gitignored .libreelec/options; text unless set. Each value is one case arm: the
# workspace's binaries built and put in /usr/bin, and what the image needs for them. A new
# value also goes into the check in tools/tern/libreelec.sh (write_options), where its
# error shows: LibreELEC plans a build reading each package.mk with its output hidden, so
# the die below is a backstop.
# text: the core's text UI, nothing more in the image.
# spike: also tern-gpu-spike, the GPU test program run once per boot by its unit
# (docs/decisions/0012-gpu-prerequisites.md, point 6), and LibreELEC's mesa, unchanged:
# EGL, GLES and GBM for v3d and vc4, from projects/RPi/options (OPENGLES="mesa",
# DISPLAYSERVER="no", GRAPHIC_DRIVERS="vc4"), so no X11, Wayland or LLVM.
# probe: the text tern-shell as usual, and tern-shell built a second time with the GPU
# probe front end (sources/ui/probe), /usr/bin/tern-shell-probe, run once per boot before
# tern-shell by its unit; mesa as for spike.
# home: tern-shell built with Home (sources/ui/home) as its only front end, no text UI; mesa
# as for spike; a drop-in for tern-shell.service that keeps Mesa's shader cache in
# /storage/.cache/tern-shell.
PKG_TERN_UI="${TERN_UI:-text}"
PKG_TERN_BINS="tern-shell"
# cargo's feature arguments, for a front end other than the default (text)
PKG_TERN_FEATURES=""
case "${PKG_TERN_UI}" in
  text) ;;
  spike)
    PKG_DEPENDS_TARGET+=" mesa"
    PKG_TERN_BINS+=" tern-gpu-spike"
    ;;
  probe)
    PKG_DEPENDS_TARGET+=" mesa"
    ;;
  home)
    PKG_DEPENDS_TARGET+=" mesa"
    PKG_TERN_FEATURES="--no-default-features --features home"
    ;;
  *)
    die "TERN_UI: text, spike, probe or home (docs/workflows/build.md, \"The front end\")"
    ;;
esac
# a change of TERN_UI rebuilds the package
PKG_STAMP="TERN_UI=${PKG_TERN_UI}"

# docs/decisions/0008-tern-shell-no-kodi.md, docs/workflows/build.md
#
# The Cargo workspace is sources/, which scripts/unpack copies into the build directory,
# so any change to it changes the package's stamp and rebuilds it. Crates come from
# crates.io as the build runs, pinned by sources/Cargo.lock (--locked), into the
# toolchain's CARGO_HOME.

make_target() {
  # Tuned for the Pi 5's Cortex-A76, as the C packages are. Linked by gcc's default, bfd,
  # not gold as the C packages are (rustc warns gold is deprecated and buggy with Rust).
  # bfd prints "'comprehension' seems corrupted" or "bad subsection length" for each of
  # the sysroot's libraries, whose .ARM.attributes gold wrote unparsable: harmless.
  export RUSTFLAGS="-C target-cpu=${TARGET_CPU}"

  # The hardware path (cfg(tern_hw)): the build scripts compile the C files in
  # core/tern-media/csrc and core/tern-display/csrc with CC and CFLAGS against the
  # sysroot's FFmpeg, libdrm and ALSA headers, and link those libraries.
  export TERN_HW=1
  export TERN_SYSROOT="${SYSROOT_PREFIX}"

  # only the front end's binaries (PKG_TERN_BINS, each a crate with a binary of its name):
  # another UI's crate may link libraries this image doesn't have
  local bin args=""
  for bin in ${PKG_TERN_BINS}; do
    args+=" --package ${bin}"
  done

  # probe: first tern-shell with the probe front end, kept as tern-shell-probe; the build
  # below writes the text one over target/…/release/tern-shell
  if [ "${PKG_TERN_UI}" = "probe" ]; then
    cargo build \
      --target ${TARGET_NAME} \
      --release \
      --locked \
      --package tern-shell \
      --no-default-features \
      --features probe
    cp ${PKG_BUILD}/.${TARGET_NAME}/target/${TARGET_NAME}/release/tern-shell \
       ${PKG_BUILD}/.${TARGET_NAME}/target/${TARGET_NAME}/release/tern-shell-probe
  fi

  cargo build \
    --target ${TARGET_NAME} \
    --release \
    --locked \
    ${args} \
    ${PKG_TERN_FEATURES}
}

makeinstall_target() {
  local bin

  mkdir -p ${INSTALL}/usr/bin
    for bin in ${PKG_TERN_BINS}; do
      cp ${PKG_BUILD}/.${TARGET_NAME}/target/${TARGET_NAME}/release/${bin} \
         ${INSTALL}/usr/bin
    done
    if [ "${PKG_TERN_UI}" = "probe" ]; then
      cp ${PKG_BUILD}/.${TARGET_NAME}/target/${TARGET_NAME}/release/tern-shell-probe \
         ${INSTALL}/usr/bin
    fi

  # Anything but text: the unit of the program it adds (home: a drop-in for tern-shell.service),
  # and a file naming the front end, which tells the image apart from a text one
  # (docs/workflows/build.md, "The front end")
  if [ "${PKG_TERN_UI}" = "spike" ]; then
    mkdir -p ${INSTALL}/usr/lib/systemd/system
      cp ${PKG_DIR}/system.d.opt/tern-gpu-spike.service ${INSTALL}/usr/lib/systemd/system
  fi
  if [ "${PKG_TERN_UI}" = "probe" ]; then
    mkdir -p ${INSTALL}/usr/lib/systemd/system
      cp ${PKG_DIR}/system.d.opt/tern-gpu-probe.service ${INSTALL}/usr/lib/systemd/system
  fi
  if [ "${PKG_TERN_UI}" = "home" ]; then
    mkdir -p ${INSTALL}/usr/lib/systemd/system/tern-shell.service.d
      cp ${PKG_DIR}/system.d.opt/tern-shell.service.d/home.conf \
         ${INSTALL}/usr/lib/systemd/system/tern-shell.service.d
  fi
  if [ "${PKG_TERN_UI}" != "text" ]; then
    mkdir -p ${INSTALL}/usr/share/tern-shell
      echo "TERN_UI=${PKG_TERN_UI}" >${INSTALL}/usr/share/tern-shell/tern-ui
  fi

  # copied to /storage/.config/ at each boot by LibreELEC's userconfig-setup
  mkdir -p ${INSTALL}/usr/config
    cp ${PKG_DIR}/config/tern-shell.conf.sample ${INSTALL}/usr/config

  # copied into /storage/.cache/services by tern-sshd-defaults.service
  mkdir -p ${INSTALL}/usr/share/services
    cp ${PKG_DIR}/config/sshd.conf ${INSTALL}/usr/share/services
}

post_install() {
  local dir="${INSTALL}/usr/lib/systemd/system"
  local list="${TERN_MEDIA_MOUNT}"
  local -a urls names units
  local url name unit what type options i j
  local trace="" keys="${INSTALL}/usr/share/tern-shell/keys.conf"

  enable_service tern.target
  enable_service tern-shell.service
  enable_service tern-sshd-defaults.service
  if [ "${PKG_TERN_UI}" = "spike" ]; then
    enable_service tern-gpu-spike.service
  fi
  if [ "${PKG_TERN_UI}" = "probe" ]; then
    enable_service tern-gpu-probe.service
  fi

  # The audio languages wanted: TERN_AUDIO_LANG in the gitignored .libreelec/options,
  # baked in as the image's default of the setting player.audio_language, in the image's
  # defaults file (tern_core::store::IMAGE_DEFAULTS_PATH; docs/tern-shell/architecture.md,
  # "Settings"). A language is personal setup, so the repository sets none; unset, nothing
  # is generated and the program has no preference. The box's settings screen still
  # changes it (the user's store is the layer above). Codes of 2 or 3 letters (or any),
  # separated by commas; the program checks each against its language table at start.
  if [ -n "${TERN_AUDIO_LANG}" ]; then
    if [ ${#TERN_AUDIO_LANG} -gt 64 ] ||
       [[ ! "${TERN_AUDIO_LANG}" =~ ^[A-Za-z]{2,3}(,[A-Za-z]{2,3})*$ ]]; then
      die "TERN_AUDIO_LANG: 2- or 3-letter codes, comma-separated (ger,eng), 64 at most"
    fi
    mkdir -p ${INSTALL}/usr/share/tern-shell
      cat >${INSTALL}/usr/share/tern-shell/defaults.conf <<EOF
# The image's defaults for tern-shell's settings, from the build's options (tern-shell's
# package.mk); the box's own settings override them.
player.audio_language=${TERN_AUDIO_LANG}
EOF
      chmod 0644 ${INSTALL}/usr/share/tern-shell/defaults.conf
  fi

  # The library's service keys: TERN_TMDB_KEY and TERN_MDBLIST_KEY in the gitignored
  # .libreelec/options, written to /usr/share/tern-shell/keys.conf (mode 0600, root's in
  # the image) as library.tmdb_key=<value> and library.mdblist_key=<value>, only the ones
  # set; no file when neither is. The program reads it as the starting values of those
  # settings (docs/decisions/0013-the-library.md). An image built with a key is personal,
  # for its owner only (docs/workflows/build.md, "Options"). A value is never printed:
  # tracing (set -x) is off before either variable is read and back on after, a refused
  # value is not named, and it is written by the printf builtin, quoted, so no character
  # in it is special.
  case "$-" in
    *x*)
      trace="yes"
      set +x
      ;;
  esac
  # a control character (a newline) would start another line, another setting
  if [[ "${TERN_TMDB_KEY}${TERN_MDBLIST_KEY}" = *[[:cntrl:]]* ]]; then
    die "TERN_TMDB_KEY, TERN_MDBLIST_KEY: one line each, no control characters"
  fi
  rm -f "${keys}"
  if [ -n "${TERN_TMDB_KEY}" ] || [ -n "${TERN_MDBLIST_KEY}" ]; then
    # created 0600, then written: never readable by others
    mkdir -p ${INSTALL}/usr/share/tern-shell
      install -m 0600 /dev/null "${keys}"
      if [ -n "${TERN_TMDB_KEY}" ]; then
        printf 'library.tmdb_key=%s\n' "${TERN_TMDB_KEY}" >>"${keys}"
      fi
      if [ -n "${TERN_MDBLIST_KEY}" ]; then
        printf 'library.mdblist_key=%s\n' "${TERN_MDBLIST_KEY}" >>"${keys}"
      fi
  fi
  if [ -n "${trace}" ]; then
    set -x
  fi

  # The test media shares (milestone 0): TERN_MEDIA_MOUNT in the gitignored
  # .libreelec/options, a space-separated list of nfs://host/path or
  # smb://host/share/path, without credentials. Each is mounted at
  # /storage/network/<name>, <name> being its URL's last path component; /storage/network
  # itself is a local directory (tmpfiles.d/tern-shell.conf). Unset, nothing is generated.
  # The value is private: it is never printed, and an image built with it is for its owner
  # only. Install steps rerun on every image build, so a change takes effect at the next.

  # letters, digits, . _ - / : and the spaces between the URLs only, checked before the
  # list is split: no tab or newline, nothing systemd or mount would read differently, and
  # no comma, so nothing can be added to the options
  if [[ "${list}" = *[!A-Za-z0-9._/:\ -]* ]]; then
    die "TERN_MEDIA_MOUNT: URLs separated by spaces (letters, digits, ._-/ in each)"
  fi
  read -r -a urls <<<"${list}"

  # Every URL is checked before any unit is written: one bad URL stops the build.
  for i in "${!urls[@]}"; do
    url="${urls[i]}"
    # the host starts with a letter or digit, so mount can't take it for an option
    if [[ ! "${url}" =~ ^(nfs|smb)://[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9._/-]+$ ]]; then
      die "TERN_MEDIA_MOUNT, share $((i + 1)): nfs://host/path or smb://host/share/path"
    fi
    name="${url##*/}"
    case "${name}" in
      "" | .* | -*)
        die "TERN_MEDIA_MOUNT, share $((i + 1)): the last path component names its folder in /storage/network: not empty, not starting with . or -"
        ;;
    esac
    for j in "${!names[@]}"; do
      if [ "${names[j]}" = "${name}" ]; then
        die "TERN_MEDIA_MOUNT: shares $((j + 1)) and $((i + 1)) end in the same path component, so both would be the same folder in /storage/network"
      fi
    done
    # The unit name, as systemd-escape --path /storage/network/<name> writes it: each /
    # is a -, and of the characters allowed here only - is escaped, as \x2d (a leading .
    # would be too, but is refused above). systemd takes names of up to 255 characters.
    unit="storage-network-${name//-/\\x2d}"
    if [ $((${#unit} + 10)) -gt 255 ]; then
      die "TERN_MEDIA_MOUNT, share $((i + 1)): the last path component is too long"
    fi
    names+=("${name}")
    units+=("${unit}")
  done

  for i in "${!urls[@]}"; do
    url="${urls[i]}"
    name="${names[i]}"
    unit="${units[i]}"

    # Tern never writes to a network share (CLAUDE.md; docs/workflows/build.md, "Test
    # media"): read-only, fixed here, with no option or setting that changes it; nothing
    # on the share is executable, a device or set-uid. soft: a server that stops answering
    # returns an error (EIO) after timeo x (retrans + 1) = 10 s, not blocking for ever.
    # NFS: nolock keeps locks local (no statd or lockd; the image has no rpc.statd, which
    # an NFSv3 mount without it would need); retry=0, one attempt per access. CIFS: no
    # byte-range locks sent; a silent server is dropped after 3 echo intervals. The NFS
    # version is left to mount.nfs: v4 first, v3 if the server has no such v4 path; never
    # v2, which the kernel lacks (patches/libreelec/0003-linux-no-nfsv2-client.patch). No
    # vers= here: v4 must stay possible.
    options="ro,nosuid,nodev,noexec,noatime,soft"
    case "${url}" in
      nfs://*)
        url="${url#nfs://}"
        what="${url%%/*}:/${url#*/}"
        type="nfs"
        options+=",timeo=50,retrans=1,nolock,retry=0"
        ;;
      smb://*)
        what="//${url#smb://}"
        type="cifs"
        options+=",guest,nobrl,echo_interval=2"
        ;;
    esac
    if [[ ",${options}," != ,ro,* || ",${options}," = *,rw,* ]]; then
      die "${unit}.mount: the options must be read-only"
    fi

    # Mounted on first access, not at boot: a server that is down never holds up the boot
    # or tern-shell, and each access tries again. No wait for the network (connman's
    # network-online.service can take 30 s): without it the mount fails at once and the
    # next access retries. TimeoutSec bounds an access that triggers the mount; never
    # refused for too many starts, so the automount doesn't give up. Unmounted after
    # 10 minutes unused.
    cat >"${dir}/${unit}.mount" <<EOF
[Unit]
Description=Network media share ${name}, read-only (TERN_MEDIA_MOUNT)
DefaultDependencies=no
After=network.target
Conflicts=umount.target
Before=umount.target
StartLimitIntervalSec=0

[Mount]
What=${what}
Where=/storage/network/${name}
Type=${type}
Options=${options}
TimeoutSec=10
EOF

    cat >"${dir}/${unit}.automount" <<EOF
[Unit]
Description=Network media share ${name}, mounted on first access (TERN_MEDIA_MOUNT)

[Automount]
Where=/storage/network/${name}
TimeoutIdleSec=600

[Install]
WantedBy=tern.target
EOF
    enable_service "${unit}.automount"
  done
}
