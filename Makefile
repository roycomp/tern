# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Tern builds with LibreELEC at the commit in libreelec.pin, checked out into libreelec/ by
# tools/tern/libreelec.sh (docs/workflows/build.md):
#
#   make image                       the SD card image and the update .tar, in target/
#   make generic                     the same without your own build-options, as a fresh clone
#                                    builds it: nothing personal in it
#   make release | system | noobs    LibreELEC's other image targets
#   make package PKG=tern-shell      build one package (and what it needs)
#   make clean-package PKG=tern-shell
#   make run CMD="tools/pkgcheck tern-shell"   one of LibreELEC's scripts or tools
#   make prepare | status            only prepare libreelec/; show the pin and the patches

LE := tools/tern/libreelec.sh

.PHONY: all release system image generic noobs package clean-package run prepare status

all: release

release system image generic noobs prepare status:
	$(LE) $@

package:
	$(LE) build $(PKG)

clean-package:
	$(LE) clean $(PKG)

run:
	$(LE) run $(CMD)
