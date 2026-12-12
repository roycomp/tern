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
  local dir="${INSTALL}/usr/lib/systemd/system"
  local url="${TERN_MEDIA_MOUNT}"
  local what type options

  enable_service tern.target
  enable_service tern-shell.service
  enable_service tern-sshd-defaults.service

  # The test media share (milestone 0): TERN_MEDIA_MOUNT in the gitignored
  # .libreelec/options, nfs://host/export/path or smb://host/share/path, without
  # credentials, at /storage/network. Unset, nothing is generated. The value is private:
  # it is never printed, and an image built with it is for its owner only. Install steps
  # rerun on every image build, so a change takes effect at the next.
  [ -n "${url}" ] || return 0

  # letters, digits and . _ - / only: nothing systemd or mount would read differently,
  # and no comma, so nothing can be added to the options; the host starts with a letter
  # or digit, so mount can't take it for an option
  if [[ ! "${url}" =~ ^(nfs|smb)://[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9._/-]+$ ]]; then
    die "TERN_MEDIA_MOUNT: nfs://host/export or smb://host/share (letters, digits, ._-/)"
  fi

  # Tern never writes to a network share (CLAUDE.md; docs/workflows/build.md, "Test
  # media"): read-only, fixed here, with no option or setting that changes it; nothing on
  # the share is executable, a device or set-uid. soft: a server that stops answering
  # returns an error (EIO) after timeo x (retrans + 1) = 10 s, not blocking for ever.
  # NFS: nolock keeps locks local (no statd or lockd; the image has no rpc.statd, which
  # an NFSv3 mount without it would need); retry=0, one attempt per access. CIFS: no
  # byte-range locks sent; a silent server is dropped after 3 echo intervals.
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
    die "storage-network.mount: the options must be read-only"
  fi

  # Mounted on first access, not at boot: a server that is down never holds up the boot
  # or tern-shell, and each access tries again. No wait for the network (connman's
  # network-online.service can take 30 s): without it the mount fails at once and the
  # next access retries. TimeoutSec bounds an access that triggers the mount; never
  # refused for too many starts, so the automount doesn't give up. Unmounted after
  # 10 minutes unused.
  cat >"${dir}/storage-network.mount" <<EOF
[Unit]
Description=Network media share, read-only (TERN_MEDIA_MOUNT)
DefaultDependencies=no
After=network.target
Conflicts=umount.target
Before=umount.target
StartLimitIntervalSec=0

[Mount]
What=${what}
Where=/storage/network
Type=${type}
Options=${options}
TimeoutSec=10
EOF

  cat >"${dir}/storage-network.automount" <<EOF
[Unit]
Description=Network media share, mounted on first access (TERN_MEDIA_MOUNT)

[Automount]
Where=/storage/network
TimeoutIdleSec=600

[Install]
WantedBy=tern.target
EOF
  enable_service storage-network.automount
}
