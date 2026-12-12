#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# Tests the storage-network-<name> units that package.mk's post_install generates from
# TERN_MEDIA_MOUNT, with made-up hosts, outside LibreELEC's build: post_install runs
# against a scratch INSTALL with LibreELEC's own enable_service. Not installed into the
# image.
#
#   packages/tern/tern-shell/tests/test-media-mount.sh
#
# Needs libreelec/ (make prepare). Checks the unit names against systemd-escape and runs
# systemd-analyze verify on the units when the host has them. Prints "all N checks
# passed".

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

# generate <case> <value>: post_install into ${scratch}/<case>, with its status
generate() {
  local install="${scratch}/$1"
  mkdir -p "${install}/usr/lib/systemd/system"
  cp "${pkg}"/system.d/* "${install}/usr/lib/systemd/system/"
  (
    set +u
    die() { echo "$1" >"${install}.died"; exit 1; }
    eval "$(sed -n '/^enable_service() {$/,/^}$/p' "${functions}")"
    # shellcheck source=../package.mk
    . "${pkg}/package.mk"
    INSTALL="${install}"
    TERN_MEDIA_MOUNT="$2"
    post_install
  )
}

units() { echo "${scratch}/$1/usr/lib/systemd/system"; }
# unit <case> <unit name>: the generated file
unit() { echo "$(units "$1")/$2"; }
has_line() { grep -qxF -- "$2" "$1"; }
# the generated units of a case, by name, sorted
generated() {
  find "$(units "$1")" -maxdepth 1 -name 'storage-network*' -printf '%f\n' | sort
}
no_unit() { [ -z "$(generated "$1")" ]; }
# exactly these units: generated <case> = the rest, sorted
only_units() {
  local case="$1"
  shift
  [ "$(generated "${case}")" = "$(printf '%s\n' "$@" | sort)" ]
}

# every Options= line holds ro first and nothing that makes the mount writable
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

# the automount is wanted by tern.target, a link to the unit next to it
enabled() {
  local link
  link="$(units "$1")/tern.target.wants/$2"
  [ -L "${link}" ] && [ "$(readlink "${link}")" = "../$2" ] && [ -f "${link}" ]
}

# started by the automounts only: no .mount is wanted by anything
mounts_not_enabled() {
  [ -z "$(find "${scratch}/$1" -name 'storage-network*.mount' -type l)" ]
}

# the name matches systemd's own escaping of the path, when the host has systemd-escape
escaped() {
  command -v systemd-escape >/dev/null || return 0
  [ "$(systemd-escape --path --suffix="${2##*.}" "$1")" = "$2" ]
}

# share <case> <unit base> <name> <What> <Type> <Options>: one share's two units
share() {
  local case="$1" base="$2" name="$3" what="$4" type="$5" options="$6"
  local m a
  m="$(unit "${case}" "${base}.mount")"
  a="$(unit "${case}" "${base}.automount")"
  check "${case} ${name}: unit name" escaped "/storage/network/${name}" "${base}.mount"
  check "${case} ${name}: What" has_line "${m}" "What=${what}"
  check "${case} ${name}: Where" has_line "${m}" "Where=/storage/network/${name}"
  check "${case} ${name}: Type" has_line "${m}" "Type=${type}"
  check "${case} ${name}: Options" has_line "${m}" "Options=${options}"
  check "${case} ${name}: read-only" read_only "${m}"
  check "${case} ${name}: TimeoutSec" has_line "${m}" "TimeoutSec=10"
  check "${case} ${name}: no network-online wait" has_line "${m}" "DefaultDependencies=no"
  check "${case} ${name}: no start limit" has_line "${m}" "StartLimitIntervalSec=0"
  check "${case} ${name}: no [Install] in the mount" \
    eval "! grep -q '^\[Install\]' '${m}'"
  check "${case} ${name}: automount Where" has_line "${a}" \
    "Where=/storage/network/${name}"
  check "${case} ${name}: automount idle" has_line "${a}" "TimeoutIdleSec=600"
  check "${case} ${name}: automount enabled" enabled "${case}" "${base}.automount"
}

nfs_options="ro,nosuid,nodev,noexec,noatime,soft,timeo=50,retrans=1,nolock,retry=0"
smb_options="ro,nosuid,nodev,noexec,noatime,soft,guest,nobrl,echo_interval=2"

# unset or blank: nothing
check "unset: post_install succeeds" generate none ""
check "unset: no units" no_unit none
check "blank: post_install succeeds" generate blank "   "
check "blank: no units" no_unit blank

# one share: at /storage/network/<name>, as in the list form, never at /storage/network
check "nfs: generated" generate nfs "nfs://nas.example/srv"
share nfs storage-network-srv srv "nas.example:/srv" nfs "${nfs_options}"
check "nfs: only its units" only_units nfs \
  storage-network-srv.mount storage-network-srv.automount
check "nfs: mount not enabled" mounts_not_enabled nfs

check "nfs-deep: generated" generate nfs-deep "nfs://nas.example/srv/media/films"
share nfs-deep storage-network-films films "nas.example:/srv/media/films" nfs \
  "${nfs_options}"

check "smb: generated" generate smb "smb://nas.example/media"
share smb storage-network-media media "//nas.example/media" cifs "${smb_options}"
check "smb: only its units" only_units smb \
  storage-network-media.mount storage-network-media.automount

# two shares, one of them with a - in its name (\x2d in the unit's file name)
check "two: generated" generate two \
  "nfs://nas.example/srv/films smb://files.example/media/box-sets"
share two storage-network-films films "nas.example:/srv/films" nfs "${nfs_options}"
share two 'storage-network-box\x2dsets' box-sets "//files.example/media/box-sets" cifs \
  "${smb_options}"
check "two: only their units" only_units two \
  storage-network-films.mount storage-network-films.automount \
  'storage-network-box\x2dsets.mount' 'storage-network-box\x2dsets.automount'
check "two: mounts not enabled" mounts_not_enabled two

# extra spaces between and around; . and _ need no escaping
check "spaces: generated" generate spaces \
  "  nfs://nas.example/srv/films_4k.v2    nfs://nas.example/srv/b-2-c  "
share spaces storage-network-films_4k.v2 films_4k.v2 "nas.example:/srv/films_4k.v2" \
  nfs "${nfs_options}"
share spaces 'storage-network-b\x2d2\x2dc' b-2-c "nas.example:/srv/b-2-c" nfs \
  "${nfs_options}"

# the longest name systemd takes: 255 characters with .automount
long="$(printf 'a%.0s' {1..229})"
check "long: generated" generate long "nfs://nas.example/srv/${long}"
share long "storage-network-${long}" "${long}" "nas.example:/srv/${long}" nfs \
  "${nfs_options}"

# refused: the build stops, and no unit at all is written
n=0
for bad in "nfs://nas.example/srv,rw" "nfs://nas.example/srv rw" \
  "nfs://nas.example/srv"$'\n'"Options=rw" "smb://user:secret@nas.example/media" \
  "smb://nas.example/media;rw" "nfs://nas.example" "nfs://nas.example/" \
  "ftp://nas.example/srv" "nfs://nas.example:2049/export" \
  "NFS://nas.example/srv" "nfs://-o/export" "smb://-nas.example/media" \
  "nfs://nas.example/srv/"$'\t'"nfs://nas.example/other" \
  "nfs://nas.example/srv/" "nfs://nas.example/srv//" "nfs://nas.example/srv/." \
  "nfs://nas.example/srv/.." "nfs://nas.example/srv/.hidden" \
  "nfs://nas.example/srv/-o" "nfs://nas.example/srv/${long}a" \
  "nfs://nas.example/a/films smb://files.example/films" \
  "nfs://nas.example/films nfs://nas.example/films" \
  "nfs://nas.example/a/x nfs://nas.example/b/y smb://files.example/c/x" \
  "nfs://nas.example/srv/films nfs://nas.example/srv,rw" \
  "nfs://nas.example/srv/films smb://files.example/media/shows nfs://nas.example/" \
  "smb://files.example/media/shows nfs://-o/export"; do
  n=$((n + 1))
  check "refused: case ${n}" eval "! generate bad${n} \"\${bad}\""
  check "refused: case ${n} died" test -s "${scratch}/bad${n}.died"
  check "refused: case ${n} no units" no_unit "bad${n}"
done
# the value is never printed: not in the messages of the duplicate and bad-second cases
check "refused: no value in the message" eval \
  "! grep -q -e films -e nas.example -e files.example '${scratch}'/bad2[1-6].died"

# systemd's own check of the generated units
if command -v systemd-analyze >/dev/null; then
  for case in nfs smb two spaces long; do
    mapfile -t files < <(generated "${case}")
    check "${case}: systemd-analyze verify" \
      eval '(cd "$(units "${case}")" && systemd-analyze verify "${files[@]/#/./}")'
  done
fi

echo "all ${ok} checks passed"
