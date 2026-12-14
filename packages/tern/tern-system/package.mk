# SPDX-License-Identifier: GPL-2.0-or-later
# Copyright (C) 2009-2016 Stephan Raue (stephan@openelec.tv)
# Copyright (C) 2017-present Team LibreELEC (https://libreelec.tv)
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Adapted from LibreELEC's packages/mediacenter/LibreELEC-settings/package.mk (its install steps).

PKG_NAME="tern-system"
PKG_VERSION="1.0"
# GPL-2.0-only: what the package installs is mostly LibreELEC's, and its backup-restore is
# GPL-2.0-only (its factory-reset GPL-2.0-or-later)
PKG_LICENSE="GPL-2.0-only"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
# Python3: backup-restore; e2fsprogs, util-linux: factory-reset (mke2fs, tune2fs, blkid)
PKG_DEPENDS_TARGET="toolchain systemd Python3 e2fsprogs util-linux"
# rebuilt when LibreELEC's settings package changes, at a new pin
PKG_NEED_UNPACK="$(get_pkg_directory LibreELEC-settings)"
PKG_LONGDESC="The boot's parts of the settings add-on, the hostname, the journal size."
PKG_TOOLCHAIN="manual"

# docs/decisions/0008-tern-shell-no-kodi.md, docs/workflows/build.md
#
# LibreELEC's boot picks backup-restore.target or factory-reset.target (busybox's
# libreelec-target-generator) when /storage/.restore/ holds a backup or a reset was asked
# for. Those targets, their units and scripts come with the settings add-on, which isn't
# built without Kodi; without them the Pi would boot to rescue, with no SSH. They are taken
# from the pinned LibreELEC's package at build time, unchanged, as it installs them.

makeinstall_target() {
  local settings unit

  settings="$(get_pkg_directory LibreELEC-settings)"

  mkdir -p ${INSTALL}/usr/lib/libreelec
    cp ${settings}/scripts/backup-restore ${settings}/scripts/factory-reset \
       ${INSTALL}/usr/lib/libreelec
    sed -e "s/@DISTRONAME@/${DISTRONAME}/g" \
      -i ${INSTALL}/usr/lib/libreelec/{backup-restore,factory-reset}
    chmod 0755 ${INSTALL}/usr/lib/libreelec/{backup-restore,factory-reset}

  mkdir -p ${INSTALL}/usr/lib/systemd/system
    for unit in backup-restore.service backup-restore.target \
                factory-reset.service factory-reset.target; do
      cp ${settings}/system.d/${unit} ${INSTALL}/usr/lib/systemd/system
    done

  # a bigger journal, in RAM. In /etc: LibreELEC's /usr/lib/systemd/journald.conf.d is a
  # link to /storage/.cache/journald.conf.d.
  mkdir -p ${INSTALL}/etc/systemd/journald.conf.d
    cp ${PKG_DIR}/journald.conf.d/00-tern.conf ${INSTALL}/etc/systemd/journald.conf.d
}

post_install() {
  local dropin="${INSTALL}/usr/lib/systemd/system/network-base.service.d"

  enable_service backup-restore.service
  enable_service factory-reset.service

  # The default hostname, DISTRO_HOSTNAME (lower case; the kernel's default is DISTRONAME),
  # set just before LibreELEC's network-base-setup, which then sets the one in
  # /storage/.cache/hostname where a box has one.
  if [[ ! "${DISTRO_HOSTNAME}" =~ ^[a-z0-9][a-z0-9-]*$ ]]; then
    die "DISTRO_HOSTNAME: lower-case letters, digits and -"
  fi
  mkdir -p ${dropin}
    cat >${dropin}/tern-hostname.conf <<EOT
# Tern's default hostname (tern-system, DISTRO_HOSTNAME in distributions/Tern/options)
[Service]
ExecStartPre=/bin/sh -c 'echo ${DISTRO_HOSTNAME} >/proc/sys/kernel/hostname'
EOT
}
