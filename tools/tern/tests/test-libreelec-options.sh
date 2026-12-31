#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# Tests write_options of tools/tern/libreelec.sh: the options file it generates for
# LibreELEC, read as LibreELEC's scripts read it, on a made-up repository in a scratch
# directory with made-up personal options. A plain image has them; a generic one (make
# generic, TERN_GENERIC=yes) has none of them, from build-options or the environment, keeps
# what chooses the front end, and is named -generic; a ~/.libreelec/options stops it.
#
#   tools/tern/tests/test-libreelec-options.sh
#
# Prints "all N checks passed".

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$(dirname "${here}")/libreelec.sh"
scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT
ok=0

# the function under test, from the script itself
eval "$(sed -n -e '/^die() {$/,/^}$/p' -e '/^write_options() {$/,/^}$/p' "${script}")"

repo="${scratch}/repo"
checkout="${scratch}/repo/libreelec"
home="${scratch}/home"
mkdir -p "${checkout}" "${home}"
cat >"${repo}/build-options" <<'END'
TERN_TMDB_KEY="made-up-key"
TERN_MEDIA_MOUNT="nfs://box.invalid/media"
TERN_LATER="an option added later"
END
write_options

# read_options [NAME=value]...: what a build has after the options file, with only these in
# its environment: the front end, the name's end, and the personal values
read_options() {
  # shellcheck disable=SC2016
  env -i PATH="${PATH}" HOME="${home}" TERN_LIBREELEC_SH=yes "$@" bash -ec '
    die() { echo "died: $*"; exit 1; }
    . "$1"
    . "$1"
    echo "${TERN_UI:-home} ${IMAGE_SUFFIX} [${TERN_TMDB_KEY}${TERN_MEDIA_MOUNT}${TERN_LATER}]"
  ' _ "${checkout}/.libreelec/options" 2>&1 || true
}

# is <what> <expected> [NAME=value]...
is() {
  local what="$1" want="$2" got
  shift 2
  got="$(read_options "$@")"
  if [ "${got}" != "${want}" ]; then
    printf 'FAIL: %s\n  wanted: %s\n  got:    %s\n' "${what}" "${want}" "${got}" >&2
    exit 1
  fi
  ok=$((ok + 1))
}

all="made-up-keynfs://box.invalid/mediaan option added later"
is "a plain image has the developer's options" "home home [${all}]"
is "a generic one has none" "home home-generic []" TERN_GENERIC=yes
is "nor those of the environment" "home home-generic []" \
  TERN_GENERIC=yes TERN_TMDB_KEY=k TERN_LATER=l
is "the front end is still chosen" "text text-generic []" TERN_GENERIC=yes TERN_UI=text
is "the audit tool too" "home home-audit-generic []" TERN_GENERIC=yes TERN_AUDIT=yes
is "only yes is generic" "home home [${all}]" TERN_GENERIC=no

# an option can't name a personal image generic
echo 'TERN_GENERIC="yes"' >>"${repo}/build-options"
is "an image with the options is never named generic" "home home [${all}]"

# LibreELEC reads this one after Tern's
mkdir -p "${home}/.libreelec"
: >"${home}/.libreelec/options"
is "the home directory's options stop a generic build" \
  "died: make generic: LibreELEC would read ${home}/.libreelec/options too: move it away first" \
  TERN_GENERIC=yes
is "and no other" "home home [${all}]"
rm -r "${home}/.libreelec"

# a fresh clone has no build-options: the same image, by either command
rm "${repo}/build-options"
is "a clone's plain image" "home home []"
is "a clone's generic image" "home home-generic []" TERN_GENERIC=yes

echo "all ${ok} checks passed"
