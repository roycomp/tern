#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

# Tests check_copies and sync_tern of tools/tern/libreelec.sh, the check and the copy of
# Tern's directories into libreelec/, on made-up repository and checkout trees in a
# scratch directory: never the real libreelec/. A file Tern moved or deleted since the
# last copy is removed by the copy; a file made, changed, moved or copied (cp -p, mv) into
# the copy since then is refused, also at the stamp's very time, unless it equals Tern's;
# rsync --delete stays inside Tern's directories.
#
#   tools/tern/tests/test-libreelec-copies.sh
#
# Needs rsync. Prints "all N checks passed".

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$(dirname "${here}")/libreelec.sh"
command -v rsync >/dev/null || { echo "rsync is needed" >&2; exit 1; }

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT
ok=0
# an old time for Tern's files, well before any stamp
old="@1700000000"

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

# the functions under test, from the script itself
eval "$(sed -n -e '/^die() {$/,/^}$/p' -e '/^check_copies() {$/,/^}$/p' \
  -e '/^sync_tern() {$/,/^}$/p' "${script}")"

# setup <case>: a repository with Tern's directories, a checkout with a LibreELEC file in
# packages/ and distributions/, Tern's directories copied in once (the stamp after it)
setup() {
  repo="${scratch}/$1/repo"
  checkout="${scratch}/$1/libreelec"
  synced="${checkout}/.git/tern-synced"
  tern_dirs="distributions/Tern packages/tern"
  mkdir -p "${repo}/distributions/Tern" "${repo}/packages/tern/app/sources/crates/a/src" \
    "${repo}/packages/tern/app/system.d" "${repo}/packages/tern/empty" \
    "${checkout}/.git" "${checkout}/packages/sysutils/foo" \
    "${checkout}/distributions/LibreELEC"
  echo options >"${repo}/distributions/Tern/options"
  echo mk >"${repo}/packages/tern/app/package.mk"
  echo lib >"${repo}/packages/tern/app/sources/crates/a/src/lib.rs"
  echo toml >"${repo}/packages/tern/app/sources/crates/a/Cargo.toml"
  echo unit >"${repo}/packages/tern/app/system.d/app.service"
  echo gone >"${repo}/packages/tern/app/sources/old.txt"
  echo node >"${repo}/packages/tern/app/sources/node"
  mkdir -p "${repo}/packages/tern/app/sources/dir"
  echo in >"${repo}/packages/tern/app/sources/dir/in"
  ln -s ../package.mk "${repo}/packages/tern/app/sources/link"
  ln -s nowhere "${repo}/packages/tern/app/sources/dangling"
  find "${repo}" -exec touch -h -d "${old}" {} +
  echo le >"${checkout}/packages/sysutils/foo/package.mk"
  echo le >"${checkout}/distributions/LibreELEC/options"
  touch -d "${old}" "${checkout}/packages/sysutils/foo/package.mk" \
    "${checkout}/distributions/LibreELEC/options"
  sync_tern
}

# run_check <case>: check_copies, its message in <case>.out, its status
run_check() {
  (check_copies) 2>"${scratch}/$1.out"
}

# stamp_at <offset in ns> <file>...: set the files' time to the stamp's plus the offset
stamp_at() {
  local t ns sec offset="$1"
  shift
  t="$(date -r "${synced}" +%s.%N)"
  sec="${t%.*}"
  ns=$((10#${t#*.} + offset))
  while [ "${ns}" -lt 0 ]; do ns=$((ns + 1000000000)); sec=$((sec - 1)); done
  touch -h -d "@${sec}.$(printf '%09d' "${ns}")" "$@"
}

same_trees() {
  local d

  for d in packages/tern distributions/Tern; do
    diff -r --no-dereference "${repo}/${d}" "${checkout}/${d}" >/dev/null || return 1
  done
}

le_files_kept() {
  [ -f "${checkout}/packages/sysutils/foo/package.mk" ] &&
    [ -f "${checkout}/distributions/LibreELEC/options" ]
}

no_since_left() { [ ! -e "${checkout}/.git/tern-synced-since" ]; }

refused() { grep -qF -- "$2" "${scratch}/$1.out"; }

not() { ! "$@"; }

# future <seconds>: the stamp that far ahead, so that the change times of the files a case
# then touches stay before it and only their modification times are under test
future() {
  touch -d "@$(($(date +%s) + $1))" "${synced}"
}

# 1. a copy as the last copy left it; rsync's own writes are before the stamp
setup clean
check "clean: rsync's writes before the stamp" \
  test -z "$(find "${checkout}/packages/tern" "${checkout}/distributions/Tern" \
    \( -newer "${synced}" -o -cnewer "${synced}" \) -print)"
check "clean: check passes" run_check clean
check "clean: no reference file left" no_since_left
sync_tern
check "clean: copy equals Tern's" same_trees

# 2. Tern moved crates/ to core/, deleted a file, a directory became empty, a file became
# a directory and a directory a file, a symlink moved
setup moved
s="${repo}/packages/tern/app/sources"
mkdir "${s}/core"
mv "${s}/crates/a" "${s}/core/a" && rmdir "${s}/crates"
rm "${s}/old.txt"
rm "${repo}/packages/tern/app/system.d/app.service"
rm "${s}/node" && mkdir "${s}/node" && echo x >"${s}/node/x"
rm -r "${s}/dir" && echo file >"${s}/dir"
mv "${s}/link" "${s}/core/link"
check "moved: check passes" run_check moved
sync_tern
check "moved: copy equals Tern's" same_trees
check "moved: no crates/ left in the copy" \
  test ! -e "${checkout}/packages/tern/app/sources/crates"
check "moved: emptied system.d/ is empty in the copy" \
  test -z "$(ls -A "${checkout}/packages/tern/app/system.d")"
check "moved: LibreELEC's files in packages/ and distributions/ kept" le_files_kept

# 3. a file made in the copy after the last copy
setup made
echo new >"${checkout}/packages/tern/app/sources/new.rs"
check "made: refused" not run_check made
check "made: named" refused made "libreelec/packages/tern/app/sources/new.rs: made or \
changed there; Tern's packages/tern/ has none"
check "made: no reference file left" no_since_left

# 4. a file in both, edited in the copy
setup edited
echo edit >>"${checkout}/distributions/Tern/options"
check "edited: refused" not run_check edited
check "edited: named with Tern's file" refused edited \
  "libreelec/distributions/Tern/options: changed there; the real file is \
distributions/Tern/options"

# 5. a file Tern moved that the copy also edited
setup moved-edited
s="${repo}/packages/tern/app/sources"
mkdir "${s}/core" && mv "${s}/crates/a" "${s}/core/a"
echo edit >>"${checkout}/packages/tern/app/sources/crates/a/src/lib.rs"
check "moved and edited: refused" not run_check moved-edited
check "moved and edited: named" refused moved-edited \
  "libreelec/packages/tern/app/sources/crates/a/src/lib.rs: made or changed there"
check "moved and edited: only that file" \
  test "$(grep -c '^  libreelec/' "${scratch}/moved-edited.out")" = 1

# 6. modification times at the stamp: a file only in the copy at the stamp's very time is
# refused, 1 ns before it is the last copy's and removed; a changed file in both at the
# stamp's time or after is refused
setup equal
s="${checkout}/packages/tern/app/sources"
mk="${checkout}/packages/tern/app/package.mk"
rm "${repo}/packages/tern/app/sources/old.txt"
future 100
stamp_at 0 "${s}/old.txt"
check "equal, only in copy: refused" not run_check equal
check "equal, only in copy: named" refused equal \
  "libreelec/packages/tern/app/sources/old.txt:"
stamp_at -1 "${s}/old.txt"
check "1 ns before, only in copy: check passes" run_check equal
sync_tern
check "1 ns before, only in copy: removed" test ! -e "${s}/old.txt"
future 100
echo edit >>"${mk}"
stamp_at 0 "${mk}"
check "equal, in both: refused" not run_check equal
check "equal, in both: named" refused equal "libreelec/packages/tern/app/package.mk: \
changed there; the real file is packages/tern/app/package.mk"
stamp_at 1 "${mk}"
check "1 ns after, in both: refused" not run_check equal
# the stamp at a whole second (the borrow in check_copies)
touch -d "@$(($(date +%s) + 200)).000000000" "${synced}"
stamp_at 0 "${mk}"
check "whole-second stamp, equal: refused" not run_check equal
stamp_at -1 "${mk}"
check "whole-second stamp, 1 ns before: check passes" run_check equal

# 7. symlinks: the link's own time counts, not its target's
setup links
echo target >"${scratch}/links/target"
ln -s "${scratch}/links/target" "${repo}/packages/tern/app/sources/ext"
touch -h -d "${old}" "${repo}/packages/tern/app/sources/ext"
sync_tern
s="${checkout}/packages/tern/app/sources"
touch "${scratch}/links/target"
check "old link to a fresh target: check passes" run_check links
rm "${repo}/packages/tern/app/sources/ext" "${repo}/packages/tern/app/sources/link"
check "old links Tern removed: check passes" run_check links
ln -s elsewhere "${s}/newlink"
check "link made in the copy: refused" not run_check links
check "link made in the copy: named" refused links \
  "libreelec/packages/tern/app/sources/newlink:"
rm "${s}/newlink"
sync_tern
check "links: copy equals Tern's" same_trees
check "links: removed links gone" eval '[ ! -L "${s}/ext" ] && [ ! -L "${s}/link" ]'

# 8. no stamp: nothing to compare with, the copy is made afresh
setup nostamp
echo stray >"${checkout}/packages/tern/app/stray"
rm "${synced}"
check "no stamp: check passes" run_check nostamp
sync_tern
check "no stamp: stray file removed" test ! -e "${checkout}/packages/tern/app/stray"
check "no stamp: stamp written" test -f "${synced}"

# 9. files brought into the copy with old modification times: their change time is new
setup old-times
s="${checkout}/packages/tern/app/sources"
echo kept >"${scratch}/old-times/kept"
touch -d "${old}" "${scratch}/old-times/kept"
cp -p "${scratch}/old-times/kept" "${s}/copied"
check "cp -p into the copy: refused" not run_check old-times
check "cp -p into the copy: named" refused old-times \
  "libreelec/packages/tern/app/sources/copied: made or changed there"
rm "${s}/copied"
mv "${scratch}/old-times/kept" "${s}/moved"
check "mv into the copy: refused" not run_check old-times
check "mv into the copy: named" refused old-times \
  "libreelec/packages/tern/app/sources/moved: made or changed there"
rm "${s}/moved"
mv "${s}/old.txt" "${s}/renamed.txt"
check "renamed in the copy: refused" not run_check old-times
mv "${s}/renamed.txt" "${s}/old.txt"
echo other >"${scratch}/old-times/mk"
touch -d "${old}" "${scratch}/old-times/mk"
cp -p "${scratch}/old-times/mk" "${checkout}/packages/tern/app/package.mk"
check "cp -p over a file in both: refused" not run_check old-times
cp -p "${repo}/packages/tern/app/package.mk" "${checkout}/packages/tern/app/package.mk"
check "cp -p of Tern's own file: check passes" run_check old-times

# 10. a copy cut short before the stamp: Tern's changes copied, the stamp not touched
setup cut-short
echo changed >"${repo}/packages/tern/app/package.mk"
rsync -a --delete --checksum "${repo}/packages/tern/" "${checkout}/packages/tern/"
check "cut short: check passes" run_check cut-short
sync_tern
check "cut short: copy equals Tern's" same_trees

# 11. a copy that is a link: rsync would write outside libreelec/
setup linked
mkdir "${scratch}/linked/outside"
echo mine >"${scratch}/linked/outside/mine"
rm -r "${checkout}/packages/tern"
ln -s "${scratch}/linked/outside" "${checkout}/packages/tern"
check "linked: copy refused" not eval '(sync_tern) 2>/dev/null'
check "linked: nothing outside deleted" test -f "${scratch}/linked/outside/mine"

echo "all ${ok} checks passed"
