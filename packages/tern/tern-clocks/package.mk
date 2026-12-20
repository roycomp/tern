# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-clocks"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="systemd"
PKG_LONGDESC="Keeps the Pi 5's GPU powered between key presses and its CPU clock quick."
PKG_TOOLCHAIN="manual"

# Two settings for a smooth UI, both on the box's idle-to-busy edge, neither able to fail
# the boot (docs/libreelec/overview.md, "Clocks"):
# scripts/install copies udev.d and system.d:
# - the udev rule sets v3d's runtime-PM autosuspend delay when the driver binds (the
#   driver's own 50 ms puts the GPU to sleep between two key presses);
# - tern-cpufreq.service, after LibreELEC's cpufreq.service, sets ondemand's sampling_rate
#   and up_threshold so that the clock rises within a frame or two.

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-cpufreq ${INSTALL}/usr/bin/tern-cpufreq
    chmod 0755 ${INSTALL}/usr/bin/tern-cpufreq
}

post_install() {
  enable_service tern-cpufreq.service
}
