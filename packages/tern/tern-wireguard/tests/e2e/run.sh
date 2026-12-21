#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Runs tern-wireguard's end-to-end test (e2e.py) in a rootless, privileged podman
# container with no network of its own: everything it talks to is in namespaces inside
# it, so this machine's network is never touched. Needs podman and the kernel's wireguard
# and nftables modules; the image is built once (that step downloads Ubuntu packages).
#
#   packages/tern/tern-wireguard/tests/e2e/run.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
pkg=$(cd "$here/../.." && pwd)
image=localhost/tern-wireguard-test:1

[ "$(id -u)" -ne 0 ] || {
  echo "run.sh: not as root (the test relies on a rootless container)" >&2
  exit 1
}
podman image exists "$image" || podman build -q -t "$image" "$here"
exec podman run --rm --privileged --network=none --name "tern-wireguard-e2e-$$" \
  -v "$pkg:/pkg:ro" "$image" python3 -I -B /pkg/tests/e2e/e2e.py "$@"
