# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-wireguard"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="toolchain Python3 busybox nftables systemd wireguard-tools"
PKG_LONGDESC="Sends everything between the box and the internet through a WireGuard tunnel (ADR-0020)."
PKG_TOOLCHAIN="manual"

# tern-wireguard keeps one wg-quick config (/storage/.config/tern-wireguard.conf) and,
# while it is on, lets nothing reach the internet outside the tunnel
# (docs/decisions/0020-wireguard-for-the-whole-box.md, docs/workflows/wireguard.md; the
# tool's docstring has the interface and how it is done). It needs the kernel's wireguard
# and nftables modules (WIREGUARD_SUPPORT=yes, inherited from LibreELEC).

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-wireguard-launcher ${INSTALL}/usr/bin/tern-wireguard
    chmod 0755 ${INSTALL}/usr/bin/tern-wireguard

  # the program itself as a compiled module, so that status doesn't compile it each time
  mkdir -p ${INSTALL}/usr/lib/tern-wireguard
    cp ${PKG_DIR}/scripts/tern-wireguard \
      ${INSTALL}/usr/lib/tern-wireguard/tern_wireguard.py
    python_compile ${INSTALL}/usr/lib/tern-wireguard
}

post_install() {
  # the guard closes the way before the network is up; the service raises the tunnel; the
  # path unit starts it when a config is copied in
  enable_service tern-wireguard-guard.service
  enable_service tern-wireguard.service
  enable_service tern-wireguard.path
}
