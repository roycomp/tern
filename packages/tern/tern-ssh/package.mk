# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-ssh"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="busybox systemd"
PKG_LONGDESC="Root helper for SSH's choice: on or off, and root's password (ADR-0017)."
PKG_TOOLCHAIN="manual"

# tern-ssh is run by tern-shell (as root), once per request, and answers on its standard
# output; there is no unit and no path watch because the new password has to arrive on
# standard input, never in a file or on a command line. It switches SSH through LibreELEC's
# own files (/storage/.cache/services/sshd.conf, sshd.disabled; tern-sshd-defaults.service
# honours the second) and sshd.service, and changes root's hash in /storage/.cache/shadow
# with busybox's cryptpw (SHA-512; this build's busybox has no chpasswd). The tool's
# header has the interface (docs/decisions/0017-phone-setup-first-boot-and-ssh.md).

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-ssh ${INSTALL}/usr/bin/tern-ssh
    chmod 0755 ${INSTALL}/usr/bin/tern-ssh

  # the image's root password, for "is it still the default?" (the tool never stores a
  # password a user sets; this one is public, it is in distributions/Tern/options)
  mkdir -p ${INSTALL}/usr/share/tern-ssh
    printf '%s\n' "${ROOT_PASSWORD}" >${INSTALL}/usr/share/tern-ssh/default-password
    chmod 0644 ${INSTALL}/usr/share/tern-ssh/default-password
}
