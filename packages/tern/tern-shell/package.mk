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
# gitignored build-options; home unless set (or set empty). Each value is one case arm: the
# workspace's binaries built and put in /usr/bin, and what the image needs for them. A new
# value also goes into the check in tools/tern/libreelec.sh (write_options), where its
# error shows: LibreELEC plans a build reading each package.mk with its output hidden, so
# the die below is a backstop.
# text: the core's text UI, nothing more in the image (the minimal one).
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
# TERN_AUDIT=yes (only with home): also Home's measuring tool, /usr/bin/tern-home-audit, the
# crate's test binary (sources/ui/home/src/audit.rs, which draws every UI scenario offscreen
# and prints times and pixel hashes), cross-built and stripped, never started by anything:
# run by hand over SSH, to measure the UI on the Pi's own GPU (docs/workflows/build.md,
# "The audit tool"). Unset or no, the package is as without the option.
# TERN_AUDIT_BEFORE=<absolute path> (only with TERN_AUDIT=yes): also an earlier commit's
# measuring tool, already built for the Pi, as /usr/bin/tern-home-audit-before.
PKG_TERN_UI="${TERN_UI:-home}"
PKG_TERN_AUDIT="${TERN_AUDIT:-no}"
PKG_TERN_AUDIT_BEFORE="${TERN_AUDIT_BEFORE:-}"
PKG_TERN_BINS="tern-shell"
# cargo's feature arguments, for a front end other than Cargo's own default (the text UI)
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
case "${PKG_TERN_AUDIT}" in
  no) ;;
  yes)
    [ "${PKG_TERN_UI}" = "home" ] ||
      die "TERN_AUDIT=yes needs TERN_UI=home (docs/workflows/build.md, \"The audit tool\")"
    ;;
  *)
    die "TERN_AUDIT: yes or no (docs/workflows/build.md, \"The audit tool\")"
    ;;
esac
if [ -n "${PKG_TERN_AUDIT_BEFORE}" ]; then
  [ "${PKG_TERN_AUDIT}" = "yes" ] && [ -f "${PKG_TERN_AUDIT_BEFORE}" ] ||
    die "TERN_AUDIT_BEFORE: an existing file, with TERN_AUDIT=yes (docs/workflows/build.md)"
fi
# a change of TERN_UI, TERN_AUDIT or TERN_AUDIT_BEFORE's file rebuilds the package
PKG_STAMP="TERN_UI=${PKG_TERN_UI}"
if [ "${PKG_TERN_AUDIT}" = "yes" ]; then
  PKG_STAMP+=" TERN_AUDIT=yes"
fi
if [ -n "${PKG_TERN_AUDIT_BEFORE}" ]; then
  PKG_STAMP+=" TERN_AUDIT_BEFORE=$(sha256sum "${PKG_TERN_AUDIT_BEFORE}" | cut -c1-16)"
fi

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

  # No build machine's path in the binary (panic messages and debug info carry source paths):
  # the home directory first, then the build tree and the toolchain's cargo home inside it,
  # the more specific ones last (rustc uses the last mapping that matches). The Rust library
  # LibreELEC built carries its paths in the build tree too, so the build directory is mapped
  # as well. docs/workflows/build.md, "Paths in the binaries".
  RUSTFLAGS+=" --remap-path-prefix=${HOME}=/home/build"
  RUSTFLAGS+=" --remap-path-prefix=${BUILD}=/build"
  RUSTFLAGS+=" --remap-path-prefix=${PKG_BUILD}=/build/tern-shell"
  RUSTFLAGS+=" --remap-path-prefix=${CARGO_HOME}=/build/cargo_home"
  export RUSTFLAGS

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

  # TERN_AUDIT: the home crate's test binary (its lib tests, with the audit), built for the
  # target with the same RUSTFLAGS (target CPU, path remapping), profile and libraries as the
  # program; the fake core is its dev-dependency, so it is in this binary only. cargo names the
  # executable in its JSON messages (the file's name carries a hash); the diagnostics stay
  # rendered on stderr.
  if [ "${PKG_TERN_AUDIT}" = "yes" ]; then
    cargo test \
      --target ${TARGET_NAME} \
      --release \
      --locked \
      --no-run \
      --lib \
      --package tern-home-ui \
      --message-format json-render-diagnostics \
      >${PKG_BUILD}/.${TARGET_NAME}/audit-messages.json
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' \
      ${PKG_BUILD}/.${TARGET_NAME}/audit-messages.json \
      >${PKG_BUILD}/.${TARGET_NAME}/audit-executable
    [ "$(wc -l <${PKG_BUILD}/.${TARGET_NAME}/audit-executable)" = "1" ] ||
      die "TERN_AUDIT: cargo test named no single test executable for tern-home-ui"
  fi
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

  # TERN_AUDIT: the measuring tool, stripped (the test binary carries the debug info of
  # a release build), no unit and no link: run by hand
  if [ "${PKG_TERN_AUDIT}" = "yes" ]; then
    install -m 0755 "$(cat ${PKG_BUILD}/.${TARGET_NAME}/audit-executable)" \
      ${INSTALL}/usr/bin/tern-home-audit
    ${STRIP} ${INSTALL}/usr/bin/tern-home-audit
    if [ -n "${PKG_TERN_AUDIT_BEFORE}" ]; then
      install -m 0755 "${PKG_TERN_AUDIT_BEFORE}" ${INSTALL}/usr/bin/tern-home-audit-before
    fi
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
      if [ "${PKG_TERN_AUDIT}" = "yes" ]; then
        echo "TERN_AUDIT=yes" >>${INSTALL}/usr/share/tern-shell/tern-ui
      fi
  fi

  # copied to /storage/.config/ at each boot by LibreELEC's userconfig-setup
  mkdir -p ${INSTALL}/usr/config
    cp ${PKG_DIR}/config/tern-shell.conf.sample ${INSTALL}/usr/config

  # copied into /storage/.cache/services by tern-sshd-defaults.service
  mkdir -p ${INSTALL}/usr/share/services
    cp ${PKG_DIR}/config/sshd.conf ${INSTALL}/usr/share/services
}

post_install() {
  local trace="" list keys
  local -a urls names
  local url name type path i j

  # Tracing (set -x) is off from here to the end of post_install, first of all, before any
  # private value (the media addresses, the service addresses and keys) is read: they are
  # never printed. It is back on at the very end.
  case "$-" in
    *x*)
      trace="yes"
      set +x
      ;;
  esac
  list="${TERN_MEDIA_MOUNT}"
  keys="${INSTALL}/usr/share/tern-shell/keys.conf"

  enable_service tern.target
  enable_service tern-shell.service
  enable_service tern-sshd-defaults.service
  if [ "${PKG_TERN_UI}" = "spike" ]; then
    enable_service tern-gpu-spike.service
  fi
  if [ "${PKG_TERN_UI}" = "probe" ]; then
    enable_service tern-gpu-probe.service
  fi

  # The image's defaults file (tern_core::store::IMAGE_DEFAULTS_PATH; docs/tern-shell/
  # architecture.md, "Settings"), from the gitignored build-options; the box's own settings
  # (its settings screen) are the layer above. Personal setup, so the repository sets none;
  # nothing set, no file.
  # - TERN_AUDIO_LANG: the setting player.audio_language. Codes of 2 or 3 letters,
  #   separated by commas; the program checks each against its language table at start.
  # - TERN_RADARR_URL, TERN_SONARR_URL: radarr.url and sonarr.url (docs/decisions/
  #   0015-requests-to-radarr-and-sonarr.md), http:// or https:// and no space or control
  #   character, 200 at most; the program checks them again (TextRule::ArrUrl) and ignores
  #   one it refuses. Private (an address on the user's LAN): never printed.
  if [ -n "${TERN_AUDIO_LANG}" ]; then
    if [ ${#TERN_AUDIO_LANG} -gt 64 ] ||
       [[ ! "${TERN_AUDIO_LANG}" =~ ^[A-Za-z]{2,3}(,[A-Za-z]{2,3})*$ ]]; then
      die "TERN_AUDIO_LANG: 2- or 3-letter codes, comma-separated (ger,eng), 64 at most"
    fi
  fi
  for url in "${TERN_RADARR_URL}" "${TERN_SONARR_URL}"; do
    if [ -n "${url}" ] &&
       { [ ${#url} -gt 200 ] || [[ ! "${url}" =~ ^https?://[^[:space:][:cntrl:]]+$ ]]; }; then
      die "TERN_RADARR_URL, TERN_SONARR_URL: http:// or https://, no spaces, 200 at most"
    fi
  done
  rm -f ${INSTALL}/usr/share/tern-shell/defaults.conf
  if [ -n "${TERN_AUDIO_LANG}${TERN_RADARR_URL}${TERN_SONARR_URL}" ]; then
    mkdir -p ${INSTALL}/usr/share/tern-shell
    (
      echo "# The image's defaults for tern-shell's settings, from the build's options"
      echo "# (tern-shell's package.mk); the box's own settings override them."
      if [ -n "${TERN_AUDIO_LANG}" ]; then
        printf 'player.audio_language=%s\n' "${TERN_AUDIO_LANG}"
      fi
      if [ -n "${TERN_RADARR_URL}" ]; then
        printf 'radarr.url=%s\n' "${TERN_RADARR_URL}"
      fi
      if [ -n "${TERN_SONARR_URL}" ]; then
        printf 'sonarr.url=%s\n' "${TERN_SONARR_URL}"
      fi
    ) >${INSTALL}/usr/share/tern-shell/defaults.conf
    chmod 0644 ${INSTALL}/usr/share/tern-shell/defaults.conf
  fi

  # The service keys: TERN_TMDB_KEY, TERN_MDBLIST_KEY, TERN_OPENSUBTITLES_KEY,
  # TERN_RADARR_KEY and TERN_SONARR_KEY in the gitignored build-options, written to
  # /usr/share/tern-shell/keys.conf (mode 0600, root's in the image) as library.tmdb_key=,
  # library.mdblist_key=, library.opensubtitles_key=, radarr.api_key= and
  # sonarr.api_key=<value>, only the ones set; no file when none is. The program reads it as
  # the starting values of those secret settings (docs/decisions/0013-the-library.md,
  # 0015-requests-to-radarr-and-sonarr.md, 0021-subtitles-found-online.md). An image built
  # with a key is personal,
  # for its owner only (docs/workflows/build.md, "Options"). A value is never printed:
  # tracing (set -x) is off (above) before any is read and back on at the end, a refused value
  # is not named, and it is written by the printf builtin, quoted, so no character
  # in it is special.
  # a control character (a newline) would start another line, another setting
  if [[ "${TERN_TMDB_KEY}${TERN_MDBLIST_KEY}${TERN_OPENSUBTITLES_KEY}${TERN_RADARR_KEY}${TERN_SONARR_KEY}" = *[[:cntrl:]]* ]]; then
    die "TERN_TMDB_KEY, TERN_MDBLIST_KEY, TERN_OPENSUBTITLES_KEY, TERN_RADARR_KEY, TERN_SONARR_KEY: one line each, no control characters"
  fi
  rm -f "${keys}"
  if [ -n "${TERN_TMDB_KEY}${TERN_MDBLIST_KEY}${TERN_OPENSUBTITLES_KEY}${TERN_RADARR_KEY}${TERN_SONARR_KEY}" ]; then
    # created 0600, then written: never readable by others
    mkdir -p ${INSTALL}/usr/share/tern-shell
      install -m 0600 /dev/null "${keys}"
      if [ -n "${TERN_TMDB_KEY}" ]; then
        printf 'library.tmdb_key=%s\n' "${TERN_TMDB_KEY}" >>"${keys}"
      fi
      if [ -n "${TERN_MDBLIST_KEY}" ]; then
        printf 'library.mdblist_key=%s\n' "${TERN_MDBLIST_KEY}" >>"${keys}"
      fi
      if [ -n "${TERN_OPENSUBTITLES_KEY}" ]; then
        printf 'library.opensubtitles_key=%s\n' "${TERN_OPENSUBTITLES_KEY}" >>"${keys}"
      fi
      if [ -n "${TERN_RADARR_KEY}" ]; then
        printf 'radarr.api_key=%s\n' "${TERN_RADARR_KEY}" >>"${keys}"
      fi
      if [ -n "${TERN_SONARR_KEY}" ]; then
        printf 'sonarr.api_key=%s\n' "${TERN_SONARR_KEY}" >>"${keys}"
      fi
  fi
  # The test media shares (milestone 0): TERN_MEDIA_MOUNT in the gitignored
  # build-options, a space-separated list of nfs://host/path or
  # smb://host/share/path, without credentials. Each becomes a source in the image's seed,
  # /usr/share/tern-shell/sources.conf (INI, one [<name>] section each, <name> being its
  # URL's last path component, with type, host and path; an SMB share has no user, so it
  # is a guest). The box's tern-sources tool turns the effective list (the user's
  # /storage/.config/tern-sources.conf when there is one, else this seed) into read-only
  # mounts at /storage/network/<name>, and checks the list again, strictly, at every
  # boot (packages/tern/tern-sources, docs/decisions/0014-media-sources-in-settings.md);
  # /storage/network itself is a local directory (tmpfiles.d/tern-shell.conf). Unset, no
  # file is written. The value is private: it is never printed, and an image built with it
  # is for its owner only. Install steps rerun on every image build, so a change takes
  # effect at the next.

  # letters, digits, . _ - / : and the spaces between the URLs only, checked before the
  # list is split: no tab or newline, nothing systemd or mount would read differently, and
  # no comma, so nothing can be added to the options
  if [[ "${list}" = *[!A-Za-z0-9._/:\ -]* ]]; then
    die "TERN_MEDIA_MOUNT: URLs separated by spaces (letters, digits, ._-/ in each)"
  fi
  read -r -a urls <<<"${list}"

  # Every URL is checked before the seed is written: one bad URL stops the build.
  for i in "${!urls[@]}"; do
    url="${urls[i]}"
    # the host starts with a letter or digit, so mount can't take it for an option
    if [[ ! "${url}" =~ ^(nfs|smb)://[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9._/-]+$ ]]; then
      die "TERN_MEDIA_MOUNT, share $((i + 1)): nfs://host/path or smb://host/share/path"
    fi
    # no empty, . or .. component in the path (tern-sources refuses such a path)
    if [[ "/${url#*://*/}/" = *//* || "/${url#*://*/}/" = */./* || "/${url#*://*/}/" = */../* ]]; then
      die "TERN_MEDIA_MOUNT, share $((i + 1)): no empty, . or .. component in the path"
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
    # the name tern-sources takes: 48 characters at most
    if [ ${#name} -gt 48 ]; then
      die "TERN_MEDIA_MOUNT, share $((i + 1)): the last path component is too long (48 characters at most)"
    fi
    names+=("${name}")
  done

  if [ ${#urls[@]} -gt 0 ]; then
    mkdir -p ${INSTALL}/usr/share/tern-shell
      (
        printf '%s\n' "# The image's media sources, from TERN_MEDIA_MOUNT (tern-shell's package.mk)." \
          "# /storage/.config/tern-sources.conf, when there is one, is the list in use instead."
        for i in "${!urls[@]}"; do
          url="${urls[i]}"
          type="${url%%://*}"
          url="${url#*://}"
          # nfs: the export, with its leading /; smb: the share and the path in it
          path="${url#*/}"
          if [ "${type}" = "nfs" ]; then
            path="/${path}"
          fi
          printf '\n[%s]\ntype=%s\nhost=%s\npath=%s\n' "${names[i]}" "${type}" "${url%%/*}" "${path}"
        done
      ) >${INSTALL}/usr/share/tern-shell/sources.conf
      chmod 0644 ${INSTALL}/usr/share/tern-shell/sources.conf
  fi

  if [ -n "${trace}" ]; then
    set -x
  fi
}
