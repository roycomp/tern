# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-ssh"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
# Python3:host: nt-hash.py, at image time
PKG_DEPENDS_TARGET="busybox systemd Python3:host"
PKG_LONGDESC="Root helper for the box's login: SSH on or off, root's password, file sharing's with it."
PKG_TOOLCHAIN="manual"

# tern-ssh is run by tern-shell (as root), once per request, and answers on its standard
# output; no unit or path watch hands it a request because the new password has to arrive on
# standard input, never in a file or on a command line. It switches SSH through LibreELEC's
# own files (/storage/.cache/services/sshd.conf, sshd.disabled; tern-sshd-defaults.service
# honours the second) and sshd.service, and changes root's hash in /storage/.cache/shadow
# with busybox's cryptpw (SHA-512; this build's busybox has no chpasswd). The tool's
# header has the interface (docs/decisions/0017-phone-setup-first-boot-and-ssh.md).
#
# "password=default" needs the default's text: package.mk installs it as
# /usr/share/tern-ssh/default-password (mode 0600, root's) only when the build's
# ROOT_PASSWORD is Tern's public default, "tern" (distributions/Tern/options; keep the two
# in step). A build with a private ROOT_PASSWORD installs no such file, so status says
# password=unknown: a private value is never written into the image a second time.
#
# The file shares open with the same login (ADR-0025). system.d/: a drop-in that makes
# LibreELEC's smbd.service take root and that password only, and tern-samba-login.path and
# .service, which carry a password changed by hand to it. default-nt-hash (mode 0600) is the
# NT hash of the build's ROOT_PASSWORD, so that file sharing knows the password a box was
# flashed with; in a private build it is that password as far as SMB goes.
TERN_SSH_PUBLIC_DEFAULT="tern"

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-ssh ${INSTALL}/usr/bin/tern-ssh
    chmod 0755 ${INSTALL}/usr/bin/tern-ssh
}

post_install() {
  local trace=""

  # tracing (set -x) is off before the password is read and back on afterwards
  case "$-" in
    *x*)
      trace="yes"
      set +x
      ;;
  esac

  mkdir -p ${INSTALL}/usr/share/tern-ssh
    printf '%s\n' "${ROOT_PASSWORD}" |
      ${TOOLCHAIN}/bin/python3 -I -B ${PKG_DIR}/scripts/nt-hash.py \
        >${INSTALL}/usr/share/tern-ssh/default-nt-hash
    chmod 0600 ${INSTALL}/usr/share/tern-ssh/default-nt-hash

  if [ "${ROOT_PASSWORD}" = "${TERN_SSH_PUBLIC_DEFAULT}" ]; then
      printf '%s\n' "${TERN_SSH_PUBLIC_DEFAULT}" >${INSTALL}/usr/share/tern-ssh/default-password
      chmod 0600 ${INSTALL}/usr/share/tern-ssh/default-password
  fi

  if [ -n "${trace}" ]; then
    set -x
  fi

  enable_service tern-samba-login.path
}
