# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-sleep"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="Python3 rpi-eeprom"
PKG_LONGDESC="Sleep with the TV: suspend to RAM, and the bootloader's HDMI CEC wake set up by itself."
PKG_TOOLCHAIN="manual"

# tern-cec-wake keeps the bootloader's HDMI0 CEC wake sources in step with the CEC address
# tern-shell claims, so that the TV can wake a sleeping Pi (its docstring says how and when it
# writes). The suspend itself is tern-shell's (systemctl suspend when the TV goes to standby,
# docs/decisions/0024); this package only sees that it is suspend to RAM (sleep.conf.d), and
# holds it back while the bootloader is written.

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-cec-wake ${INSTALL}/usr/bin/tern-cec-wake
    chmod 0755 ${INSTALL}/usr/bin/tern-cec-wake

  # LibreELEC links /etc/systemd/sleep.conf.d to /storage, whose drop-ins override this one
  mkdir -p ${INSTALL}/usr/lib/systemd/sleep.conf.d
    cp ${PKG_DIR}/sleep.conf.d/10-tern.conf ${INSTALL}/usr/lib/systemd/sleep.conf.d
}

post_install() {
  enable_service tern-cec-wake.service
  enable_service tern-cec-wake-sleep.service
}
