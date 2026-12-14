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

# tern-cec-wake keeps the bootloader's HDMI0 CEC wake sources in step with the CEC address
# tern-shell claims, so that the TV can wake a sleeping Pi (its docstring says how and when it
# writes). It never suspends the Pi itself, and tern-shell keeps the box awake with the TV off
# for now (docs/considerations.md, "Sleep with the TV").

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-cec-wake ${INSTALL}/usr/bin/tern-cec-wake
    chmod 0755 ${INSTALL}/usr/bin/tern-cec-wake
}

post_install() {
  enable_service tern-cec-wake.service
  enable_service tern-cec-wake-sleep.service
}
