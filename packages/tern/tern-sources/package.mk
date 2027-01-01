# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

PKG_NAME="tern-sources"
PKG_VERSION="1.0"
PKG_LICENSE="MIT"
PKG_SITE="https://github.com/roycomp/tern"
PKG_URL=""
PKG_DEPENDS_TARGET="Python3 systemd"
PKG_LONGDESC="Turns the list of media sources into read-only network mounts (mounted on first access)."
PKG_TOOLCHAIN="manual"

# tern-sources reads /storage/.config/tern-sources.conf (else the image's seed,
# /usr/share/tern-shell/sources.conf, which tern-shell's recipe writes from
# TERN_MEDIA_MOUNT) and /storage/.config/tern-sources.secrets, and writes the read-only
# storage-network-<name>.mount and .automount units into /run/systemd/system, at boot and
# whenever either file changes (docs/decisions/0014-media-sources-in-settings.md). The
# tool's docstring has the file formats and the rules.
# The mounts come after tern-share-wait.service, which waits 30 s at most for connman to
# have a connection (the binary is connman's, part of every image), unless
# /storage/.config/tern-no-network-wait is there; tern-network-wait.service (10 s, before
# network-online.target) is separate, for Samba; tern-sources-warm.service then mounts what
# a slower network left unmounted (tern-sources warm). The folders under /storage/network are
# made by the tool and removed again, when it made them and they are empty and unmounted.

makeinstall_target() {
  mkdir -p ${INSTALL}/usr/bin
    cp ${PKG_DIR}/scripts/tern-sources ${INSTALL}/usr/bin/tern-sources
    chmod 0755 ${INSTALL}/usr/bin/tern-sources
}

post_install() {
  # the service runs once at boot, wanted by tern.target (which tern-shell installs, as
  # the automounts it replaces were); the path units start it again at each change
  # of the list or of the passwords, a file each
  enable_service tern-network-wait.service
  enable_service tern-sources.service
  enable_service tern-sources.path
  enable_service tern-sources-secrets.path
  enable_service tern-sources-warm.service
}
