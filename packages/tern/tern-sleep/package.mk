# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-sleep"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="Python3 rpi-eeprom"
PKG_LONGDESC="Sleep with the TV: sets up the bootloader's HDMI CEC wake by itself."
PKG_TOOLCHAIN="manual"

# docs/decisions/0007-sleep-with-the-tv.md

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-cec-wake ${INSTALL}/usr/bin/tern-cec-wake
    chmod 0755 ${INSTALL}/usr/bin/tern-cec-wake
}

post_install() {
  enable_service tern-cec-wake.service
  enable_service tern-cec-wake-sleep.service
}
