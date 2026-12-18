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
#
# "password=default" needs the default's text: package.mk installs it as
# /usr/share/tern-ssh/default-password (mode 0600, root's) only when the build's
# ROOT_PASSWORD is Tern's public default, "tern" (distributions/Tern/options; keep the two
# in step). A build with a private ROOT_PASSWORD installs nothing, so status says
# password=unknown: a private value is never written into the image a second time.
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

  if [ "${ROOT_PASSWORD}" = "${TERN_SSH_PUBLIC_DEFAULT}" ]; then
    mkdir -p ${INSTALL}/usr/share/tern-ssh
      printf '%s\n' "${TERN_SSH_PUBLIC_DEFAULT}" >${INSTALL}/usr/share/tern-ssh/default-password
      chmod 0600 ${INSTALL}/usr/share/tern-ssh/default-password
  fi

  if [ -n "${trace}" ]; then
    set -x
  fi
}
