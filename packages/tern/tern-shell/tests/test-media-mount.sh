#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# Tests the media sources seed (/usr/share/tern-shell/sources.conf) that package.mk's
# post_install writes from TERN_MEDIA_MOUNT, with made-up hosts, outside LibreELEC's
# build: post_install runs against a scratch INSTALL with LibreELEC's own enable_service.
# Then runs tern-sources (packages/tern/tern-sources) on each seed, in a scratch tree with
# a fake systemctl, and checks the storage-network-<name> units it writes: read-only in
# every one, the names, the options. Also checks the image defaults file post_install
# writes from TERN_AUDIO_LANG, TERN_RADARR_URL and TERN_SONARR_URL (refused URLs, and no
# value in any output, also under set -x), the keys file (mode 0600) it writes from
# TERN_RADARR_KEY and TERN_SONARR_KEY, and that the patched linux recipe builds the kernel
# without NFSv2. Not installed into the image.
#
#   packages/tern/tern-shell/tests/test-media-mount.sh
#
# Needs libreelec/ (make prepare) and python3. Checks the unit names against
# systemd-escape and runs systemd-analyze verify on the units when the host has them. Prints "all N checks
# passed".

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
pkg="$(dirname "${here}")"
sources_tool="$(dirname "${pkg}")/tern-sources/scripts/tern-sources"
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

# generate <case> <TERN_MEDIA_MOUNT> [TERN_AUDIO_LANG [RADARR_URL SONARR_URL RADARR_KEY
# SONARR_KEY]]: post_install into ${scratch}/<case>, with its status; its output (stdout
# and stderr, traced with set -x when TRACE is set) is in ${scratch}/<case>.out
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
    TERN_AUDIO_LANG="${3:-}"
    TERN_RADARR_URL="${4:-}"
    TERN_SONARR_URL="${5:-}"
    TERN_RADARR_KEY="${6:-}"
    TERN_SONARR_KEY="${7:-}"
    {
      if [ -n "${TRACE:-}" ]; then set -x; fi
      post_install
    } >"${install}.out" 2>&1
  ) && run "$1"
}

# the image's media sources seed of a case (written by post_install)
seed() { echo "${scratch}/$1/usr/share/tern-shell/sources.conf"; }
# run <case>: tern-sources applies the case's seed in ${scratch}/<case>.run, with a
# fake systemctl; its units are in units <case>
run() {
  local base="${scratch}/$1.run"
  mkdir -p "${base}"
  python3 -I -B - "${sources_tool}" "$(seed "$1")" "${base}" <<'PY'
import importlib.machinery, importlib.util, sys
tool, seed, base = sys.argv[1:]
loader = importlib.machinery.SourceFileLoader("tsrc", tool)
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("tsrc", loader))
loader.exec_module(m)
m.CONF = base + "/no-user-list"
m.SECRETS = base + "/no-secrets"
m.SEED = seed
m.UNITDIR = base + "/units"
m.RUNDIR = base + "/run"
m.log = lambda text: None
m.SYSTEMCTL = ["true"]
sys.exit(m.apply())
PY
}
units() { echo "${scratch}/$1.run/units"; }
# unit <case> <unit name>: the generated file
unit() { echo "$(units "$1")/$2"; }
has_line() { grep -qxF -- "$2" "$1"; }
# the generated units of a case, by name, sorted
generated() {
  find "$(units "$1")" -maxdepth 1 -name 'storage-network*' -printf '%f\n' 2>/dev/null | sort
}
no_unit() { [ -z "$(generated "$1")" ]; }
# the image itself carries no mount unit, wants nothing of them
no_image_unit() { [ -z "$(find "${scratch}/$1" -name 'storage-network*')" ]; }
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

# NFS: no version option, so mount.nfs takes v4 when the server offers it, else v3; never
# v2, which the kernel lacks (patches/libreelec/0003-linux-no-nfsv2-client.patch)
negotiated() {
  local line opt
  local -a opts
  line="$(grep '^Options=' "$1")"
  IFS=, read -r -a opts <<<"${line#Options=}"
  for opt in "${opts[@]}"; do
    case "${opt}" in
      vers=*|nfsvers=*|v2|v3|v4|v4.*|minorversion=*|mountvers=*) return 1 ;;
    esac
  done
}

# the linux recipe, as patched, builds the kernel without NFSv2 and stops the build if
# the option is still set after oldconfig
no_nfsv2_kernel() {
  local mk="${functions%/config/functions}/packages/linux/package.mk"
  # shellcheck disable=SC2016 # the recipe's own text, not expanded here
  grep -qxF '  ${PKG_BUILD}/scripts/config --disable CONFIG_NFS_V2' "${mk}" &&
    grep -qxF '  if grep -q "^CONFIG_NFS_V2=" ${PKG_BUILD}/.config; then' "${mk}"
}

# the image defaults file of a case (tern_core::store::IMAGE_DEFAULTS_PATH)
defaults_file() { echo "${scratch}/$1/usr/share/tern-shell/defaults.conf"; }
# no drop-in for tern-shell.service: an Environment= there would fix the setting
no_dropin() { [ ! -e "$(units "$1")/tern-shell.service.d" ]; }
# lang <case> <value>: the defaults file, mode 644, sets exactly that value as the
# setting, and nothing else; no drop-in
lang() {
  local f
  f="$(defaults_file "$1")"
  [ -f "${f}" ] && [ ! -L "${f}" ] && [ "$(stat -c %a "${f}")" = "644" ] &&
    [ "$(grep -v '^#' "${f}")" = "player.audio_language=$2" ] &&
    no_dropin "$1"
}
# nothing at all: no defaults file, no drop-in
no_lang() { [ ! -e "$(defaults_file "$1")" ] && no_dropin "$1"; }
# the seed's exact text after its two comment lines: the sections given, one blank line
# before each
seed_is() {
  local case="$1" want="" f
  shift
  f="$(seed "${case}")"
  for section in "$@"; do
    want+=$'\n\n'"${section}"
  done
  [ -f "${f}" ] && [ ! -L "${f}" ] && [ "$(stat -c %a "${f}")" = "644" ] &&
    [ "$(grep -c '^#' "${f}")" = "2" ] &&
    [ "$(grep -v '^#' "${f}")" = "${want:1}" ]
}
# no seed at all (nor a unit anywhere in the image)
no_seed() { [ ! -e "$(seed "$1")" ] && no_image_unit "$1"; }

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
  if [ "${type}" = "nfs" ]; then
    check "${case} ${name}: NFS version negotiated" negotiated "${m}"
  fi
  check "${case} ${name}: TimeoutSec" has_line "${m}" "TimeoutSec=10"
  check "${case} ${name}: no network-online wait" has_line "${m}" "DefaultDependencies=no"
  check "${case} ${name}: no start limit" has_line "${m}" "StartLimitIntervalSec=0"
  check "${case} ${name}: no [Install] in the mount" \
    eval "! grep -q '^\[Install\]' '${m}'"
  check "${case} ${name}: automount Where" has_line "${a}" \
    "Where=/storage/network/${name}"
  check "${case} ${name}: automount idle" has_line "${a}" "TimeoutIdleSec=600"
}

nfs_options="ro,nosuid,nodev,noexec,noatime,soft,timeo=50,retrans=1,nolock,retry=0"
smb_options="ro,nosuid,nodev,noexec,noatime,soft,guest,nobrl,echo_interval=2"

# never NFSv2: the kernel is built without it
check "kernel: no NFSv2 client" no_nfsv2_kernel

# unset or blank: nothing
check "unset: post_install succeeds" generate none ""
check "unset: no seed, no units" no_seed none
check "unset: tern-sources writes no units" no_unit none
check "unset: no defaults file, no drop-in" no_lang none
check "blank: post_install succeeds" generate blank "   "
check "blank: no seed, no units" no_seed blank
check "blank: no defaults file, no drop-in" no_lang blank

# one share: at /storage/network/<name>, as in the list form, never at /storage/network
check "nfs: generated" generate nfs "nfs://nas.example/srv"
share nfs storage-network-srv srv "nas.example:/srv" nfs "${nfs_options}"
check "nfs: only its units" only_units nfs \
  storage-network-srv.mount storage-network-srv.automount
check "nfs: seed" seed_is nfs $'[srv]\ntype=nfs\nhost=nas.example\npath=/srv'
check "nfs: the image has no unit of its own" no_image_unit nfs
check "nfs: no defaults file, no drop-in" no_lang nfs

check "nfs-deep: generated" generate nfs-deep "nfs://nas.example/srv/media/films"
share nfs-deep storage-network-films films "nas.example:/srv/media/films" nfs \
  "${nfs_options}"

check "smb: generated" generate smb "smb://nas.example/media"
share smb storage-network-media media "//nas.example/media" cifs "${smb_options}"
check "smb: seed (a guest: no user)" seed_is smb \
  $'[media]\ntype=smb\nhost=nas.example\npath=media'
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
check "two: seed" seed_is two \
  $'[films]\ntype=nfs\nhost=nas.example\npath=/srv/films' \
  $'[box-sets]\ntype=smb\nhost=files.example\npath=media/box-sets'

# extra spaces between and around; . and _ need no escaping
check "spaces: generated" generate spaces \
  "  nfs://nas.example/srv/films_4k.v2    nfs://nas.example/srv/b-2-c  "
share spaces storage-network-films_4k.v2 films_4k.v2 "nas.example:/srv/films_4k.v2" \
  nfs "${nfs_options}"
share spaces 'storage-network-b\x2d2\x2dc' b-2-c "nas.example:/srv/b-2-c" nfs \
  "${nfs_options}"

# the longest name tern-sources takes: 48 characters
long="$(printf 'a%.0s' {1..48})"
check "long: generated" generate long "nfs://nas.example/srv/${long}"
share long "storage-network-${long}" "${long}" "nas.example:/srv/${long}" nfs \
  "${nfs_options}"

# TERN_AUDIO_LANG: the image defaults file when set, nothing else changes
for v in eng ger,eng any DE,en,fra; do
  case="lang-${v//,/_}"
  check "${case}: generated" generate "${case}" "" "${v}"
  check "${case}: defaults file" lang "${case}" "${v}"
  check "${case}: no share units" no_unit "${case}"
done
check "lang with a share: generated" generate lang-nfs "nfs://nas.example/srv" ger
check "lang with a share: defaults file" lang lang-nfs ger
share lang-nfs storage-network-srv srv "nas.example:/srv" nfs "${nfs_options}"
# refused: the build stops, nothing is written, and the value isn't in the message
n=0
for bad in english ger,english e "ger;eng" "ger, eng" "ger," ",eng" "ger,,eng" "eng=x" \
  "ger"$'\n'"ExecStart=/bin/sh" "ger eng" "de-DE" "$(printf 'eng,%.0s' {1..16})eng"; do
  n=$((n + 1))
  check "lang refused: case ${n}" eval \
    "! generate langbad${n} nfs://nas.example/srv \"\${bad}\""
  check "lang refused: case ${n} died" test -s "${scratch}/langbad${n}.died"
  check "lang refused: case ${n} no defaults file, no drop-in" no_lang "langbad${n}"
  check "lang refused: case ${n} no seed, no units" no_seed "langbad${n}"
done
check "lang refused: no value in the message" eval \
  "! grep -q -e english -e ExecStart -e 'ger;' '${scratch}'/langbad*.died"

# refused: the build stops, and no seed or unit at all is written
n=0
for bad in "nfs://nas.example/srv,rw" "nfs://nas.example/srv rw" \
  "nfs://nas.example/srv"$'\n'"Options=rw" "smb://user:secret@nas.example/media" \
  "smb://nas.example/media;rw" "nfs://nas.example" "nfs://nas.example/" \
  "ftp://nas.example/srv" "nfs://nas.example:2049/srv" \
  "NFS://nas.example/srv" "nfs://-o/srv" "smb://-nas.example/media" \
  "nfs://nas.example/srv/"$'\t'"nfs://nas.example/other" \
  "nfs://nas.example/srv/" "nfs://nas.example/srv//" "nfs://nas.example/srv/." \
  "nfs://nas.example/srv/.." "nfs://nas.example/srv/.hidden" \
  "nfs://nas.example/srv/-o" "nfs://nas.example/srv/${long}a" \
  "nfs://nas.example/srv/../films" "nfs://nas.example/srv/./films" \
  "nfs://nas.example/srv//films" \
  "nfs://nas.example/a/films smb://files.example/films" \
  "nfs://nas.example/films nfs://nas.example/films" \
  "nfs://nas.example/a/x nfs://nas.example/b/y smb://files.example/c/x" \
  "nfs://nas.example/srv/films nfs://nas.example/srv,rw" \
  "nfs://nas.example/srv/films smb://files.example/media/shows nfs://nas.example/" \
  "smb://files.example/media/shows nfs://-o/srv"; do
  n=$((n + 1))
  check "refused: case ${n}" eval "! generate bad${n} \"\${bad}\""
  check "refused: case ${n} died" test -s "${scratch}/bad${n}.died"
  check "refused: case ${n} no seed, no units" no_seed "bad${n}"
done
# the value is never printed: not in the messages of the duplicate and bad-second cases
check "refused: no value in the message" eval \
  "! grep -q -e films -e nas.example -e files.example '${scratch}'/bad2[1-6].died"

# TERN_RADARR_URL, TERN_SONARR_URL: lines in the defaults file, with or without the audio
# language; invented values
keys_file() { echo "${scratch}/$1/usr/share/tern-shell/keys.conf"; }
rurl="http://arr.example:7878"
surl="https://arr.example:8989/sonarr"
# defaults_are <case> <line>...: the defaults file, mode 644, has exactly these lines
defaults_are() {
  local case="$1" f want
  shift
  f="$(defaults_file "${case}")"
  want="$(printf '%s\n' "$@")"
  [ -f "${f}" ] && [ ! -L "${f}" ] && [ "$(stat -c %a "${f}")" = "644" ] &&
    [ "$(grep -v '^#' "${f}")" = "${want}" ]
}
check "urls: generated" generate urls "" "" "${rurl}" "${surl}"
check "urls: defaults lines only" defaults_are urls "radarr.url=${rurl}" "sonarr.url=${surl}"
check "urls: no keys file" test ! -e "$(keys_file urls)"
check "radarr url alone: generated" generate urlr "" "" "${rurl}"
check "radarr url alone: defaults" defaults_are urlr "radarr.url=${rurl}"
check "sonarr url alone: generated" generate urls1 "" "" "" "${surl}"
check "sonarr url alone: defaults" defaults_are urls1 "sonarr.url=${surl}"
check "audio and urls: generated" generate audurl "" ger,eng "${rurl}" "${surl}"
check "audio and urls: defaults" defaults_are audurl "player.audio_language=ger,eng" \
  "radarr.url=${rurl}" "sonarr.url=${surl}"
# refused URLs: the build stops, nothing is written, the value is in no output
n=0
for bad in "http://arr.example:7878/a b" "ftp://arr.example/x" \
  "http://$(printf 'a%.0s' {1..194})" "http://arr.example"$'\n'"x=1" "arr.example:7878"; do
  for which in 4 5; do
    n=$((n + 1))
    args=("" "" "" "")
    args[$((which - 4))]="${bad}"
    for t in "" 1; do
      export TRACE="${t}"
      check "url refused: case ${n}${t:+ traced}" eval \
        "! generate urlbad${n}${t} '' '' \"\${args[0]}\" \"\${args[1]}\""
      check "url refused: case ${n}${t:+ traced} died" test -s "${scratch}/urlbad${n}${t}.died"
      check "url refused: case ${n}${t:+ traced} no defaults file" \
        no_lang "urlbad${n}${t}"
      check "url refused: case ${n}${t:+ traced} no value in output" eval \
        "! grep -qF -e arr.example -e aaaaaaaa '${scratch}/urlbad${n}${t}.died' \
          '${scratch}/urlbad${n}${t}.out'"
    done
  done
done
unset TRACE
# 201 characters is refused, 200 is taken
url200="http://$(printf 'a%.0s' {1..193})"
url201="${url200}a"
check "url 200: generated" generate url200 "" "" "${url200}"
check "url 200: defaults" defaults_are url200 "radarr.url=${url200}"
check "url 201: refused" eval "! generate url201 '' '' '${url201}'"

# TERN_RADARR_KEY, TERN_SONARR_KEY (with the others): keys.conf, mode 0600
rkey="0123abcd0123abcd0123abcd0123abcd"
skey="fedc9876fedc9876fedc9876fedc9876"
keys_are() {
  local case="$1" f want
  shift
  f="$(keys_file "${case}")"
  want="$(printf '%s\n' "$@")"
  [ -f "${f}" ] && [ ! -L "${f}" ] && [ "$(stat -c %a "${f}")" = "600" ] &&
    [ "$(cat "${f}")" = "${want}" ]
}
for t in "" 1; do
  export TRACE="${t}"
  check "keys${t}: generated" generate "keys${t}" "" "" "" "" "${rkey}" "${skey}"
  check "keys${t}: keys.conf" keys_are "keys${t}" "radarr.api_key=${rkey}" \
    "sonarr.api_key=${skey}"
  check "keys${t}: no defaults file" no_lang "keys${t}"
  check "keys${t}: no key in the output" eval \
    "! grep -qF -e '${rkey}' -e '${skey}' '${scratch}/keys${t}.out'"
  check "keys${t}: sonarr alone" generate "keys1${t}" "" "" "" "" "" "${skey}"
  check "keys${t}: sonarr alone, keys.conf" keys_are "keys1${t}" "sonarr.api_key=${skey}"
  check "keys${t}: with urls and audio" generate "keysall${t}" "" ger "${rurl}" "${surl}" \
    "${rkey}" "${skey}"
  check "keys${t}: with urls, keys.conf" keys_are "keysall${t}" "radarr.api_key=${rkey}" \
    "sonarr.api_key=${skey}"
  check "keys${t}: with urls, no key in the defaults file" eval \
    "! grep -qF -e '${rkey}' -e '${skey}' '$(defaults_file "keysall${t}")'"
  check "keys${t}: with urls, no key in the output" eval \
    "! grep -qF -e '${rkey}' -e '${skey}' -e arr.example '${scratch}/keysall${t}.out'"
  check "keys${t}: control character refused" eval \
    "! generate keysbad${t} '' '' '' '' \"\$(printf 'ab\\ncd')\""
  check "keys${t}: refused, no keys file" test ! -e "$(keys_file "keysbad${t}")"
done
unset TRACE

# TERN_MEDIA_MOUNT is private too: under set -x it is in no output (the trace is off
# before it is read)
mm="nfs://nas-private.example/srv/secret-media"
export TRACE=1
check "media traced: generated" generate mmtrace "${mm}"
check "media traced: seed" seed_is mmtrace $'[secret-media]\ntype=nfs\nhost=nas-private.example\npath=/srv/secret-media'
check "media traced: no value in the output" eval \
  "! grep -qF -e nas-private -e secret-media '${scratch}/mmtrace.out'"
check "media traced: refused, no value in the output" eval \
  "! generate mmtracebad 'nfs://nas-private.example/srv/secret media'"
check "media traced: refused, none in the output" eval \
  "! grep -qF -e nas-private -e 'secret media' '${scratch}/mmtracebad.died' '${scratch}/mmtracebad.out'"
unset TRACE

# nothing set: neither file
check "nothing: no keys file" test ! -e "$(keys_file none)"

# systemd's own check of the generated units (with tern.target, which the automounts
# are wanted by, beside them)
if command -v systemd-analyze >/dev/null; then
  for case in nfs smb two spaces long lang-nfs; do
    mapfile -t files < <(generated "${case}")
    check_dir="${scratch}/${case}.verify"
    mkdir -p "${check_dir}"
    cp "$(units "${case}")"/* "${pkg}/system.d/tern.target" \
      "${pkg}/../tern-sources/system.d/tern-network-wait.service" "${check_dir}/"
    check "${case}: systemd-analyze verify" \
      eval '(cd "${check_dir}" && systemd-analyze verify "${files[@]/#/./}")'
  done
  # tern-shell.service as installed with TERN_AUDIO_LANG set: nothing to say but that
  # the program isn't on this machine
  check "lang-nfs: systemd-analyze verify tern-shell.service" eval \
    '(cd "${scratch}/lang-nfs/usr/lib/systemd/system" &&
      ! systemd-analyze verify ./tern-shell.service 2>&1 |
      grep -v "Command /usr/bin/tern-shell is not executable")'
fi

echo "all ${ok} checks passed"
