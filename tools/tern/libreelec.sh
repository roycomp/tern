#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Build Tern with LibreELEC at the commit in libreelec.pin
# (docs/decisions/0009-libreelec-as-a-pinned-base.md, docs/workflows/build.md). Each command
# first prepares the gitignored libreelec/: LibreELEC checked out at the pin, Tern's
# directories copied in, patches/libreelec/ applied; then runs LibreELEC's script there.
#
#   tools/tern/libreelec.sh image              the SD card image and update (= make image)
#   tools/tern/libreelec.sh generic            the same without the developer's own options, as
#                                              a fresh clone builds it (= make generic)
#   tools/tern/libreelec.sh release|system|noobs
#                                              LibreELEC's other image targets
#   tools/tern/libreelec.sh build <pkg>[:host]...
#                                              build packages and what they need
#   tools/tern/libreelec.sh clean <pkg>...     clean packages (their builds and stamps)
#   tools/tern/libreelec.sh run <script> [args]
#                                              run one of LibreELEC's scripts or tools in
#                                              libreelec/: run tools/pkgcheck tern-shell
#   tools/tern/libreelec.sh prepare            only prepare libreelec/
#   tools/tern/libreelec.sh status             the pin, the checkout and the patches
#
# The build, download and image directories stay in the repository root:
# build.Tern-RPi5.aarch64-*/, sources/ and target/. The developer's own build-options
# (gitignored) is read where it is, never copied.

set -e

# The image's files take their modes from the build's umask: a restrictive one (077) gives
# a SYSTEM where only root can read anything, and the box's services then fail to start
# (2026-12-19). Build with the usual 022 whatever the caller's shell has.
umask 022

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
checkout="${repo}/libreelec"
pin_file="${repo}/libreelec.pin"
patch_dir="${repo}/patches/libreelec"
# the files the patches changed, with the sha256 this script left them with
state="${checkout}/.git/tern-patched"
# touched after each copy of Tern's directories
synced="${checkout}/.git/tern-synced"
# what the patches make of the pinned files (compute_patched), in a temporary directory
expected_tmp=""
expected_dir=""
tern_dirs="distributions/Tern packages/tern"

# Tern is the Raspberry Pi 5 only. LibreELEC's build, download and image directories stay in
# the repository root; a git worktree passes the main checkout's (BUILD_DIR, SOURCES_DIR).
export DISTRO="Tern" PROJECT="RPi" DEVICE="RPi5" ARCH="aarch64"
export BUILD_DIR="${BUILD_DIR:-${repo}}"
export SOURCES_DIR="${SOURCES_DIR:-${repo}/sources}"
export TARGET_DIR="${TARGET_DIR:-${repo}/target}"
# libreelec/.libreelec/options refuses to run without it
export TERN_LIBREELEC_SH="yes"
# scripts/image names the image and sets BUILD_ID after the commit it builds from: Tern's,
# not the LibreELEC checkout's
if [ -z "${CUSTOM_GIT_HASH}" ]; then
  CUSTOM_GIT_HASH="$(git -C "${repo}" rev-parse HEAD 2>/dev/null)" || CUSTOM_GIT_HASH=""
fi
[ -z "${CUSTOM_GIT_HASH}" ] || export CUSTOM_GIT_HASH

die() {
  echo "libreelec.sh: $*" >&2
  exit 1
}

msg() {
  echo "libreelec.sh: $*" >&2
}

usage() {
  sed -n '9,22p' "$0" | sed 's/^# \{0,1\}//'
  exit "${1:-0}"
}

read_pin() {
  [ -f "${pin_file}" ] || die "no libreelec.pin in ${repo}"
  pin_url="$(sed -n 's/^url=//p' "${pin_file}")"
  pin_commit="$(sed -n 's/^commit=//p' "${pin_file}")"
  [ -n "${pin_url}" ] || die "libreelec.pin: no url="
  [[ "${pin_commit}" =~ ^[0-9a-f]{40}$ ]] || die "libreelec.pin: commit= is not a full hash"
}

# the pinned commit into libreelec/.git: from this repository's own objects when it has the
# commit (no network), else from the pin's URL
fetch_pin() {
  local from="${pin_url}"

  if git -C "${checkout}" cat-file -e "${pin_commit}^{commit}" 2>/dev/null; then
    return 0
  fi
  if git -C "${repo}" cat-file -e "${pin_commit}^{commit}" 2>/dev/null; then
    from="${repo}"
  fi
  msg "fetching LibreELEC ${pin_commit:0:10} from ${from}"
  git -C "${checkout}" fetch --quiet --depth=1 --no-tags "${from}" "${pin_commit}" ||
    die "cannot fetch ${pin_commit} from ${from}"
}

# sha256 of a file, or nothing
file_hash() {
  [ -f "$1" ] && sha256sum "$1" | cut -d" " -f1
  return 0
}

recorded_hash() {
  [ -f "${state}" ] && sed -n "s|^\([0-9a-f]*\) $1\$|\1|p" "${state}"
  return 0
}

# sha256 of what the patches make of a file (compute_patched), or nothing
patched_hash() {
  [ -n "${expected_dir}" ] && file_hash "${expected_dir}/${1}"
  return 0
}

# a changed or created LibreELEC file is ours when it is as an earlier run left it, or as
# the patches make it now (a patch just written from an edit in libreelec/)
ours() {
  local hash

  hash="$(file_hash "${checkout}/$1")"
  [ -n "${hash}" ] || return 1
  [ "${hash}" = "$(recorded_hash "$1")" ] || [ "${hash}" = "$(patched_hash "$1")" ]
}

# Refuse to go on when libreelec/ holds changes this script didn't make: tracked files that
# differ from the pin other than as the patches make them, untracked files outside Tern's
# copied directories, anything staged or deleted.
check_local_changes() {
  local line code path bad=""

  while IFS= read -r line; do
    code="${line:0:2}"
    path="${line:3}"
    case "${code}" in
      "??")
        case "${path}" in
          distributions/Tern/*|packages/tern/*) continue ;;
        esac
        ours "${path}" && continue
        ;;
      " M")
        ours "${path}" && continue
        ;;
    esac
    bad+=$'\n'"  ${line}"
  done < <(git -C "${checkout}" status --porcelain=v1 --untracked-files=all)

  if [ -n "${bad}" ]; then
    die "libreelec/ has changes that neither the pin nor patches/libreelec/ explain:${bad}
Put each one in a patch in patches/libreelec/ (docs/workflows/build.md, The patches), or undo
it (git -C libreelec checkout -- <file> for a LibreELEC file, rm for a new one), then run again."
  fi
}

# Refuse to copy over edits made in the copies of Tern's directories (the paths
# LibreELEC's build errors name). The stamp is touched after each copy, and rsync's own
# writes come before it, at Tern's modification times. So a file in a copy whose
# modification or change time is from the stamp's on was made, changed, moved or copied
# in there since: refused, unless Tern's file is the same (then nothing is lost: a copy
# cut short before the stamp). The change time can't be set back, so this holds for mv,
# cp -p and tar x. A file only in a copy and older than the stamp in both times is one the
# last copy put there and Tern has since moved or deleted: sync_tern's rsync --delete
# removes it. No stamp, no copy to compare with: sync_tern copies afresh.
check_copies() {
  local dir f t since tern copy bad=""

  [ -f "${synced}" ] || return 0
  # find's -newer and -cnewer are strictly later: compare with the stamp's time less 1 ns,
  # so that a file at the stamp's very time (coarse file times) counts as changed
  t="$(date -r "${synced}" +%s.%N)"
  since="${checkout}/.git/tern-synced-since"
  if [ "$((10#${t#*.}))" -gt 0 ]; then
    touch -d "@${t%.*}.$(printf '%09d' "$((10#${t#*.} - 1))")" "${since}"
  else
    touch -d "@$((${t%.*} - 1)).999999999" "${since}"
  fi
  for dir in ${tern_dirs}; do
    [ -d "${checkout}/${dir}" ] || continue
    while IFS= read -r f; do
      tern="${repo}/${dir}/${f}"
      copy="${checkout}/${dir}/${f}"
      if [ -L "${tern}" ]; then
        [ -L "${copy}" ] && [ "$(readlink "${tern}")" = "$(readlink "${copy}")" ] &&
          continue
      elif [ -f "${tern}" ] && [ ! -L "${copy}" ]; then
        cmp -s "${tern}" "${copy}" && continue
      fi
      if [ -e "${tern}" ] || [ -L "${tern}" ]; then
        bad+=$'\n'"  libreelec/${dir}/${f}: changed there; the real file is"
        bad+=" ${dir}/${f}"
      else
        bad+=$'\n'"  libreelec/${dir}/${f}: made or changed there; Tern's ${dir}/"
        bad+=" has none"
      fi
    done < <(
      cd "${checkout}/${dir}" &&
        find . \( -type f -o -type l \) \( -newer "${since}" -o -cnewer "${since}" \) \
          -printf '%P\n' | sort
    )
  done
  rm -f "${since}"

  if [ -n "${bad}" ]; then
    die "edits in libreelec/'s copies of Tern's files, which the next copy would \
overwrite or delete:${bad}
Make each change in Tern's own file in this repository (the path named, or where Tern
moved it), then remove the copy's (rm the file, or rm -rf libreelec/packages/tern
libreelec/distributions/Tern to copy afresh) and run again."
  fi
}

# a file as it is at the pin: LibreELEC's text, or gone if a patch created it
restore() {
  if git -C "${checkout}" cat-file -e "HEAD:$1" 2>/dev/null; then
    git -C "${checkout}" checkout --quiet HEAD -- "$1"
  else
    rm -f "${checkout:?}/$1"
    (cd "${checkout}" && rmdir -p --ignore-fail-on-non-empty "$(dirname "$1")")
  fi
}

# put the files the patches changed back as they are at the pin
unpatch() {
  local path

  [ -f "${state}" ] || return 0
  while read -r _ path; do
    restore "${path}"
  done <"${state}"
  rm -f "${state}"
}

has_commit() {
  git -C "${checkout}" rev-parse -q --verify 'HEAD^{commit}' >/dev/null 2>&1
}

ensure_checkout() {
  local head

  # none yet, or a first fetch that failed or was cut short (a .git without a commit)
  if [ ! -d "${checkout}/.git" ] || ! has_commit; then
    if [ ! -d "${checkout}/.git" ]; then
      [ ! -e "${checkout}" ] || die "libreelec/ is not a git checkout: move it away"
      git init --quiet "${checkout}"
    fi
    msg "checking out LibreELEC ${pin_commit:0:10} into libreelec/"
    rm -f "${state}" "${synced}"
    fetch_pin
    git -C "${checkout}" -c advice.detachedHead=false checkout --quiet --force --detach \
      "${pin_commit}"
    return 0
  fi

  head="$(git -C "${checkout}" rev-parse HEAD)"
  # at the pin, a file equal to what the patches make is ours too
  [ "${head}" != "${pin_commit}" ] || compute_patched
  check_local_changes
  check_copies
  if [ "${head}" != "${pin_commit}" ]; then
    msg "moving libreelec/ from ${head:0:10} to ${pin_commit:0:10} (libreelec.pin)"
    unpatch
    fetch_pin
    git -C "${checkout}" -c advice.detachedHead=false checkout --quiet --detach "${pin_commit}"
  fi
}

# Make, in a temporary directory, what patches/libreelec/*.patch (in name order) make of
# the pinned files: patched_files lists them, expected_dir/a holds the results.
compute_patched() {
  local patches=() path

  [ -z "${expected_tmp}" ] || rm -rf "${expected_tmp}"
  expected_tmp="$(mktemp -d)"
  expected_dir="${expected_tmp}/a"
  # shellcheck disable=SC2064
  trap "rm -rf '${expected_tmp}'" EXIT

  shopt -s nullglob
  patches=("${patch_dir}"/*.patch)
  shopt -u nullglob

  patched_files="$(sed -n 's|^+++ b/||p' "${patches[@]}" /dev/null | sort -u)"
  mkdir -p "${expected_dir}"
  for path in ${patched_files}; do
    mkdir -p "${expected_dir}/$(dirname "${path}")"
    # a file the patch creates (--- /dev/null) starts out absent
    if git -C "${checkout}" cat-file -e "HEAD:${path}" 2>/dev/null; then
      git -C "${checkout}" show "HEAD:${path}" >"${expected_dir}/${path}"
      chmod --reference="${checkout}/${path}" "${expected_dir}/${path}"
    fi
  done
  for path in "${patches[@]}"; do
    # outside any repository, git apply patches plain files
    (cd "${expected_dir}" &&
      GIT_CEILING_DIRECTORIES="${expected_tmp}" git apply --whitespace=nowarn "${path}") ||
      die "$(basename "${path}") doesn't apply to LibreELEC ${pin_commit:0:10}:" \
        "fix it (docs/workflows/build.md, Moving the pin)"
  done
}

# Apply patches/libreelec/*.patch, in name order, to the pinned files: the result is made
# from the pin's text each time, and written only where it differs, so running again
# changes nothing and a changed or removed patch takes effect.
apply_patches() {
  local path new_state="" expected

  compute_patched

  # files an earlier run patched that no patch changes now
  if [ -f "${state}" ]; then
    while read -r _ path; do
      case $'\n'"${patched_files}"$'\n' in
        *$'\n'"${path}"$'\n'*) ;;
        *) restore "${path}" ;;
      esac
    done <"${state}"
  fi

  for path in ${patched_files}; do
    expected="${expected_dir}/${path}"
    [ -f "${expected}" ] || die "a patch removes ${path}: not supported, change it instead"
    if ! cmp -s "${expected}" "${checkout}/${path}"; then
      msg "patching ${path}"
      if [ -f "${checkout}/${path}" ]; then
        cat "${expected}" >"${checkout}/${path}"
      else
        mkdir -p "$(dirname "${checkout}/${path}")"
        cp -p "${expected}" "${checkout}/${path}"
      fi
    fi
    new_state+="$(file_hash "${checkout}/${path}") ${path}"$'\n'
  done
  printf '%s' "${new_state}" >"${state}"
}

# Copy Tern's directories in: LibreELEC finds packages with find(1), which doesn't follow
# symlinked directories. A package's stamp hashes its files' contents and paths, not their
# times, so the copy itself rebuilds nothing; --checksum leaves unchanged files alone.
sync_tern() {
  local dir

  for dir in ${tern_dirs}; do
    # rsync would write through a link, outside libreelec/
    [ ! -L "${checkout}/${dir}" ] || die "libreelec/${dir} is a link: remove it"
    mkdir -p "${checkout}/${dir}"
    rsync -a --delete --checksum "${repo}/${dir}/" "${checkout}/${dir}/"
  done
  # after the copy: check_copies looks for anything at or after it
  touch "${synced}"
}

# LibreELEC reads libreelec/.libreelec/options after the project's and device's options
# (config/options): Tern's late options first, then the developer's own build-options
# from the repository root, read in place (a generic build leaves them out); then TERN_UI's
# check and the image's name.
write_options() {
  local file="${checkout}/.libreelec/options" text

  # the developer's options moved to build-options (2026-12-18): one left at the old place
  # would be ignored without a word
  if [ -e "${repo}/.libreelec/options" ]; then
    die "${repo}/.libreelec/options: move what you need into ${repo}/build-options"
  fi

  text="# Generated by tools/tern/libreelec.sh, rewritten at each run.
# LibreELEC's scripts run here only through it, which sets DISTRO, PROJECT, DEVICE, ARCH and
# the build directories; run directly they would build LibreELEC's defaults in libreelec/.
if [ \"\${TERN_LIBREELEC_SH}\" != \"yes\" ]; then
  die \"Run LibreELEC's scripts through Tern's make or tools/tern/libreelec.sh run, not in libreelec/\"
fi
# Tern's options that must come after LibreELEC's project and device options
if [ -f \"\${DISTRO_DIR}/\${DISTRO}/late-options\" ]; then
  . \"\${DISTRO_DIR}/\${DISTRO}/late-options\"
fi
# make generic (TERN_GENERIC=yes): the image a fresh clone builds. The developer's options
# aren't read, and of the environment's TERN_ values only those that choose what is built are
# kept, so that a personal option added later is left out too.
if [ \"\${TERN_GENERIC}\" = \"yes\" ]; then
  if [ -f \"\${HOME}/.libreelec/options\" ]; then
    die \"make generic: LibreELEC would read \${HOME}/.libreelec/options too: move it away first\"
  fi
  for tern_value in \"\${!TERN_@}\"; do
    case \"\${tern_value}\" in
      TERN_GENERIC | TERN_LIBREELEC_SH | TERN_UI | TERN_AUDIT | TERN_AUDIT_BEFORE) ;;
      *) unset \"\${tern_value}\" ;;
    esac
  done
  unset tern_value
# the developer's own options (gitignored, private), read where they are
elif [ -f \"${repo}/build-options\" ]; then
  . \"${repo}/build-options\"
  # with them read it isn't generic, whatever they say
  TERN_GENERIC=\"no\"
fi
# The front end, TERN_UI (from the environment or the developer's options; Home when unset
# or empty): the values of tern-shell's package.mk, which says what each brings. Checked here
# too, where the error shows: LibreELEC plans a build reading each package.mk with its output
# hidden.
case \"\${TERN_UI:-home}\" in
  text | spike | probe | home) ;;
  *) die \"TERN_UI: text, spike, probe or home (docs/workflows/build.md, The front end)\" ;;
esac
# TERN_AUDIT=yes (the home UI's measuring tool, /usr/bin/tern-home-audit): only with home
case \"\${TERN_AUDIT:-no}\" in
  no) ;;
  yes)
    [ \"\${TERN_UI:-home}\" = \"home\" ] ||
      die \"TERN_AUDIT=yes needs TERN_UI=home (docs/workflows/build.md, The audit tool)\"
    ;;
  *) die \"TERN_AUDIT: yes or no (docs/workflows/build.md, The audit tool)\" ;;
esac
# every image is named after its front end, so that no two can be confused:
# Tern-…-home.img.gz, -text, -spike, -probe; with the audit tool, …-home-audit.img.gz; a
# generic one, …-home-generic.img.gz
case \"-\${IMAGE_SUFFIX}-\" in
  *\"-\${TERN_UI:-home}-\"*) ;;
  *) IMAGE_SUFFIX=\"\${IMAGE_SUFFIX:+\${IMAGE_SUFFIX}-}\${TERN_UI:-home}\" ;;
esac
if [ \"\${TERN_AUDIT:-no}\" = \"yes\" ]; then
  case \"-\${IMAGE_SUFFIX}-\" in
    *\"-audit-\"*) ;;
    *) IMAGE_SUFFIX=\"\${IMAGE_SUFFIX:+\${IMAGE_SUFFIX}-}audit\" ;;
  esac
fi
if [ \"\${TERN_GENERIC}\" = \"yes\" ]; then
  case \"-\${IMAGE_SUFFIX}-\" in
    *\"-generic-\"*) ;;
    *) IMAGE_SUFFIX=\"\${IMAGE_SUFFIX:+\${IMAGE_SUFFIX}-}generic\" ;;
  esac
fi"
  if [ -L "${checkout}/.libreelec" ]; then
    rm -f "${checkout}/.libreelec"
  fi
  mkdir -p "${checkout}/.libreelec"
  if [ "$(cat "${file}" 2>/dev/null)" != "${text}" ]; then
    printf '%s\n' "${text}" >"${file}"
  fi
}

# The checkout's remotes: libreelec, the pin's URL; origin, Tern's own, because
# scripts/image takes the image's BUG_REPORT_URL from the origin of the tree it runs in.
set_remotes() {
  local origin

  origin="$(git -C "${repo}" remote get-url origin 2>/dev/null)" || origin=""
  if [ "$(git -C "${checkout}" remote get-url libreelec 2>/dev/null)" != "${pin_url}" ]; then
    git -C "${checkout}" remote remove libreelec 2>/dev/null || true
    git -C "${checkout}" remote add libreelec "${pin_url}"
  fi
  if [ "$(git -C "${checkout}" remote get-url origin 2>/dev/null)" != "${origin}" ]; then
    git -C "${checkout}" remote remove origin 2>/dev/null || true
    [ -z "${origin}" ] || git -C "${checkout}" remote add origin "${origin}"
  fi
}

prepare() {
  local lock

  command -v git >/dev/null || die "git is needed"
  command -v rsync >/dev/null || die "rsync is needed"
  read_pin

  # one preparation at a time
  mkdir -p "${repo}/.work"
  exec {lock}>"${repo}/.work/libreelec.lock"
  flock "${lock}"

  ensure_checkout
  set_remotes
  apply_patches
  sync_tern
  write_options

  rm -rf "${expected_tmp}"
  expected_tmp=""
  expected_dir=""
  trap - EXIT
  flock -u "${lock}"
}

status() {
  local head patches

  read_pin
  echo "pin:      ${pin_commit} (${pin_url})"
  if [ -d "${checkout}/.git" ] && has_commit; then
    head="$(git -C "${checkout}" rev-parse HEAD)"
    echo "checkout: ${head}$([ "${head}" = "${pin_commit}" ] || echo " (not the pin: run prepare)")"
    echo "patched:  $(cut -d" " -f2 "${state}" 2>/dev/null | tr '\n' ' ')"
  elif [ -d "${checkout}/.git" ]; then
    echo "checkout: incomplete, no commit yet (run prepare)"
  else
    echo "checkout: none (run prepare)"
  fi
  shopt -s nullglob
  patches=("${patch_dir}"/*.patch)
  shopt -u nullglob
  echo "patches:  ${patches[*]##*/}"
  echo "image of: ${CUSTOM_GIT_HASH:-the checkout HEAD} (BUILD_ID, the image name)"
}

cmd="$1"
[ -n "${cmd}" ] || usage 1
shift

case "${cmd}" in
  -h|--help|help)
    usage 0
    ;;
  status)
    status
    ;;
  prepare)
    prepare
    ;;
  image)
    prepare
    cd "${checkout}"
    exec ./scripts/image mkimage "$@"
    ;;
  generic)
    export TERN_GENERIC="yes"
    prepare
    cd "${checkout}"
    exec ./scripts/image mkimage "$@"
    ;;
  release|noobs)
    prepare
    cd "${checkout}"
    exec ./scripts/image "${cmd}" "$@"
    ;;
  system)
    prepare
    cd "${checkout}"
    exec ./scripts/image "$@"
    ;;
  build)
    [ $# -gt 0 ] || die "build: which package?"
    prepare
    cd "${checkout}"
    for pkg in "$@"; do
      ./scripts/build_mt "${pkg}"
    done
    ;;
  clean)
    [ $# -gt 0 ] || die "clean: which package?"
    prepare
    cd "${checkout}"
    for pkg in "$@"; do
      ./scripts/clean "${pkg}"
    done
    ;;
  run)
    [ $# -gt 0 ] || die "run: which script? (scripts/…, tools/…)"
    prepare
    cd "${checkout}"
    script="${1#./}"
    shift
    case "${script}" in
      /*|*..*) die "run: a path inside libreelec/, such as tools/pkgcheck" ;;
    esac
    [ -f "${script}" ] && [ -x "${script}" ] || die "run: no script ${script} in libreelec/"
    exec "./${script}" "$@"
    ;;
  *)
    usage 1
    ;;
esac
