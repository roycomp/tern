#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Runs tern-wireguard's end-to-end test (e2e.py): each of its groups in a rootless,
# privileged podman container with no network of its own, side by side. Everything they
# talk to is in namespaces inside them, so this machine's network is never touched. Needs
# podman and the kernel's wireguard and nftables modules; the image is built once (that
# step downloads Ubuntu packages). A full run takes about two minutes.
#
#   packages/tern/tern-wireguard/tests/e2e/run.sh [group...]
set -eu
here=$(cd "$(dirname "${0}")" && pwd)
pkg=$(cd "${here}/../.." && pwd)
image=localhost/tern-wireguard-test:1

[ "$(id -u)" -ne 0 ] || {
  echo "run.sh: not as root (the test relies on a rootless container)" >&2
  exit 1
}
podman image exists "${image}" || podman build -q -t "${image}" "${here}"
# shellcheck disable=SC2046 # the list is words
[ "${#}" -gt 0 ] || set -- $(python3 -I -B "${here}/e2e.py" --list)

out=$(mktemp -d)
names=
for group; do
  names="${names} tern-wireguard-e2e-$$-${group}"
done
# only the containers started here; one that has ended is gone already
# shellcheck disable=SC2086 # the names are words
trap 'podman kill ${names} >/dev/null 2>&1 || :; rm -rf "${out}"' EXIT
trap 'exit 1' HUP INT TERM

for group; do
  podman run --rm --privileged --network=none --timeout 600 \
    --name "tern-wireguard-e2e-$$-${group}" -v "${pkg}:/pkg:ro" "${image}" \
    python3 -I -B /pkg/tests/e2e/e2e.py "${group}" >"${out}/${group}" 2>&1 &
  eval "pid_${group}=\${!}"      # a group's name is a shell word
done

failed=
total=0
for group; do
  eval "pid=\${pid_${group}}"
  wait "${pid}" || failed="${failed} ${group}"
  echo "== ${group}"
  cat "${out}/${group}"
  n=$(sed -n 's/^all \([0-9]*\) checks passed$/\1/p' "${out}/${group}")
  total=$((total + ${n:-0}))
done

[ -z "${failed}" ] || {
  echo "run.sh: failed:${failed}" >&2
  exit 1
}
echo "all ${total} checks passed"
