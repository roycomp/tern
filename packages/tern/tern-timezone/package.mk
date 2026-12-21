# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-timezone"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="Python3 tz"
PKG_LONGDESC="Sets the box's time zone by itself, from where its public address is."
PKG_TOOLCHAIN="manual"

# tern-timezone asks a lookup service which time zone the box's public address is in and
# makes it the system's (LibreELEC's /storage/.cache/timezone and /var/run/localtime), so
# clocks show the local time, summer time included. A zone written by hand in
# /storage/.config/tern-timezone is used instead, and nothing is asked. Nothing is asked
# either while WireGuard is on (tern-wireguard; the tool's docstring).

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-timezone ${INSTALL}/usr/bin/tern-timezone
    chmod 0755 ${INSTALL}/usr/bin/tern-timezone
}

post_install() {
  enable_service tern-timezone.service
}
