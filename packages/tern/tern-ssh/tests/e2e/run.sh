#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Runs the file shares' end-to-end test (e2e.py) in a rootless podman container with no
# network of its own: a real smbd and smbclient, started as the box starts them. Needs
# podman and libreelec/ prepared (make prepare); the image is built once (that step
# downloads Arch packages).
#
#   packages/tern/tern-ssh/tests/e2e/run.sh
set -eu
here=$(cd "$(dirname "${0}")" && pwd)
repo=$(cd "${here}/../../../../.." && pwd)
image=localhost/tern-ssh-test:1

[ "$(id -u)" -ne 0 ] || {
  echo "run.sh: not as root (the test relies on a rootless container)" >&2
  exit 1
}
[ -f "${repo}/libreelec/packages/network/samba/scripts/samba-config" ] || {
  echo "run.sh: no libreelec/ (make prepare)" >&2
  exit 1
}
podman image exists "${image}" || podman build -q -t "${image}" "${here}"
# DAC_READ_SEARCH: one of the two capabilities tern-shell leaves tern-ssh with
exec podman run --rm --network=none --timeout 300 --cap-add=DAC_READ_SEARCH \
  -v "${repo}:/repo:ro" "${image}" \
  python3 -I -B /repo/packages/tern/tern-ssh/tests/e2e/e2e.py
