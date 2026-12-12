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
PKG_DEPENDS_TARGET="toolchain cargo:host systemd ffmpeg libdrm alsa-lib v4l-utils nss-mdns"
PKG_LONGDESC="Tern's own program, in place of Kodi: the display, input, CEC and audio."
PKG_TOOLCHAIN="manual"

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
  # crates/tern-media/csrc and crates/tern-display/csrc with CC and CFLAGS against the
  # sysroot's FFmpeg, libdrm and ALSA headers, and link those libraries.
  export TERN_HW=1
  export TERN_SYSROOT="${SYSROOT_PREFIX}"

  cargo build \
    --target ${TARGET_NAME} \
    --release \
    --locked
}

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_BUILD}/.${TARGET_NAME}/target/${TARGET_NAME}/release/tern-shell \
       ${INSTALL}/usr/bin

  # copied to /storage/.config/ at each boot by LibreELEC's userconfig-setup
  mkdir -p ${INSTALL}/usr/config
    cp ${PKG_DIR}/config/tern-shell.conf.sample ${INSTALL}/usr/config

  # copied into /storage/.cache/services by tern-sshd-defaults.service
  mkdir -p ${INSTALL}/usr/share/services
    cp ${PKG_DIR}/config/sshd.conf ${INSTALL}/usr/share/services
}

post_install() {
  local unit="${INSTALL}/usr/lib/systemd/system/storage-network.mount"
  local url="${TERN_MEDIA_MOUNT}"
  local what type options

  enable_service tern.target
  enable_service tern-shell.service
  enable_service tern-sshd-defaults.service

  # The test media share (milestone 0): TERN_MEDIA_MOUNT in the gitignored
  # .libreelec/options, nfs://host/export/path or smb://host/share/path, without
  # credentials, mounted read-only at /storage/network. Unset, nothing is generated. The
  # value is private: it is never printed, and an image built with it is for its owner
  # only. Install steps rerun on every image build, so a change takes effect at the next.
  [ -n "${url}" ] || return 0

  # letters, digits and . _ - / only: nothing systemd or mount would read differently
  if [[ ! "${url}" =~ ^(nfs|smb)://[A-Za-z0-9._-]+/[A-Za-z0-9._/-]+$ ]]; then
    die "TERN_MEDIA_MOUNT: nfs://host/export or smb://host/share (letters, digits, ._-/)"
  fi
  case "${url}" in
    nfs://*)
      url="${url#nfs://}"
      what="${url%%/*}:/${url#*/}"
      type="nfs"
      options="ro"
      ;;
    smb://*)
      what="//${url#smb://}"
      type="cifs"
      options="ro,guest"
      ;;
  esac

  # Mounted once the network is up (connman, up to 30 s), as LibreELEC's mount samples
  # are. Wanted by tern.target, not multi-user.target, so that tern-shell doesn't wait.
  cat >"${unit}" <<EOF
[Unit]
Description=Test media share (TERN_MEDIA_MOUNT)
Requires=network-online.service
After=network-online.service

[Mount]
What=${what}
Where=/storage/network
Type=${type}
Options=${options}

[Install]
WantedBy=tern.target
EOF
  enable_service storage-network.mount
}
