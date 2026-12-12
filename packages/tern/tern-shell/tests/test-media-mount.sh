#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# Tests the storage-network units that package.mk's post_install generates from
# TERN_MEDIA_MOUNT, with made-up hosts, outside LibreELEC's build: post_install runs
# against a scratch INSTALL with LibreELEC's own enable_service. Not installed into the
# image.
#
#   packages/tern/tern-shell/tests/test-media-mount.sh
#
# Needs libreelec/ (make prepare). Runs systemd-analyze verify on the units when the host
# has it. Prints "all N checks passed".

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
pkg="$(dirname "${here}")"
functions="$(cd "${pkg}/../../.." && pwd)/libreelec/config/functions"
[ -f "${functions}" ] || { echo "no ${functions}: run make prepare" >&2; exit 1; }

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT
ok=0

check() {
  local what="$1"
  shift
  if "$@"; then
    ok=$((ok + 1))
  else
    echo "FAIL: ${what}" >&2
    exit 1
  fi
}

# generate <name> <value>: post_install into ${scratch}/<name>, with its status
generate() {
  local install="${scratch}/$1"
  mkdir -p "${install}/usr/lib/systemd/system"
  cp "${pkg}"/system.d/* "${install}/usr/lib/systemd/system/"
  (
    set +u
    die() { echo "$*" >"${install}.died"; exit 1; }
    eval "$(sed -n '/^enable_service() {$/,/^}$/p' "${functions}")"
    # shellcheck source=../package.mk
    . "${pkg}/package.mk"
    INSTALL="${install}"
    TERN_MEDIA_MOUNT="$2"
    post_install
  )
}

unit() { echo "${scratch}/$1/usr/lib/systemd/system/storage-network.$2"; }
has_line() { grep -qxF -- "$2" "$1"; }
no_unit() { [ ! -e "$(unit "$1" mount)" ] && [ ! -e "$(unit "$1" automount)" ]; }

# every Options= line holds ro and nothing that makes the mount writable
read_only() {
  local line opt
  local -a opts
  line="$(grep '^Options=' "$1")"
  IFS=, read -r -a opts <<<"${line#Options=}"
  [ "${opts[0]}" = "ro" ] || return 1
  for opt in "${opts[@]}"; do
    case "${opt}" in
      rw|rw=*|remount|bind|rbind|exec|suid|dev|hard|lock|brl) return 1 ;;
    esac
  done
}

# started by the automount only: the .mount itself is wanted by nothing
mount_not_enabled() {
  [ -z "$(find "${scratch}/$1" -name storage-network.mount -type l)" ]
}

# unset: nothing
check "unset: post_install succeeds" generate none ""
check "unset: no units" no_unit none

# NFS
generate nfs "nfs://nas.example/export"
m="$(unit nfs mount)"
a="$(unit nfs automount)"
check "nfs: What" has_line "${m}" "What=nas.example:/export"
check "nfs: Type" has_line "${m}" "Type=nfs"
check "nfs: Options" has_line "${m}" \
  "Options=ro,nosuid,nodev,noexec,noatime,soft,timeo=50,retrans=1,nolock,retry=0"
check "nfs: read-only" read_only "${m}"
check "nfs: TimeoutSec" has_line "${m}" "TimeoutSec=10"
check "nfs: no network-online wait" has_line "${m}" "DefaultDependencies=no"
check "nfs: no start limit" has_line "${m}" "StartLimitIntervalSec=0"
check "nfs: no [Install] in the mount" eval "! grep -q '^\[Install\]' '${m}'"
check "nfs: automount Where" has_line "${a}" "Where=/storage/network"
check "nfs: automount idle" has_line "${a}" "TimeoutIdleSec=600"
check "nfs: automount enabled" test -L \
  "${scratch}/nfs/usr/lib/systemd/system/tern.target.wants/storage-network.automount"
check "nfs: mount not enabled" mount_not_enabled nfs

generate nfs-deep "nfs://nas.example/export/media/films"
check "nfs: deep path" has_line "$(unit nfs-deep mount)" \
  "What=nas.example:/export/media/films"

# CIFS
generate smb "smb://nas.example/media"
m="$(unit smb mount)"
check "smb: What" has_line "${m}" "What=//nas.example/media"
check "smb: Type" has_line "${m}" "Type=cifs"
check "smb: Options" has_line "${m}" \
  "Options=ro,nosuid,nodev,noexec,noatime,soft,guest,nobrl,echo_interval=2"
check "smb: read-only" read_only "${m}"
check "smb: automount enabled" test -L \
  "${scratch}/smb/usr/lib/systemd/system/tern.target.wants/storage-network.automount"

# refused: nothing generated, the build stops
n=0
for bad in "nfs://nas.example/export,rw" "nfs://nas.example/export rw" \
  "nfs://nas.example/export"$'\n'"Options=rw" "smb://user:secret@nas.example/media" \
  "smb://nas.example/media;rw" "nfs://nas.example" "nfs://nas.example/" \
  "ftp://nas.example/export" "nfs://nas.example:2049/export" \
  "NFS://nas.example/export" "nfs://-o/export" "smb://-nas.example/media"; do
  n=$((n + 1))
  check "refused: case ${n}" eval "! generate bad${n} \"\${bad}\""
  check "refused: case ${n} died" test -s "${scratch}/bad${n}.died"
  check "refused: case ${n} no units" no_unit "bad${n}"
done

# systemd's own check of the generated units
if command -v systemd-analyze >/dev/null; then
  for name in nfs smb; do
    check "${name}: systemd-analyze verify" systemd-analyze verify \
      "$(unit "${name}" mount)" "$(unit "${name}" automount)"
  done
fi

echo "all ${ok} checks passed"
