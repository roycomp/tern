#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# patches/libreelec/0005: closing the Raspberry Pi's HEVC decoder with frames still being
# decoded leaves none of their buffers open. Runs the library's own functions (from the build
# tree's unpacked ffmpeg) on this machine, under gcc's sanitizers: with the patch none may be
# left; with it taken out some must be, or the test shows nothing.
#
#   tools/tern/tests/test-ffmpeg-hevc-close.sh [ffmpeg source directory]

set -eu
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
src="${1:-$(ls -d "${repo}"/build.Tern-*/build/ffmpeg-*/ 2>/dev/null | head -1)}"
[ -f "${src}/libavcodec/v4l2_req_media.c" ] || { echo "no unpacked ffmpeg: ${src}" >&2; exit 2; }
patch_file="$(ls "${repo}"/libreelec/packages/multimedia/ffmpeg/patches/rpi/0003-v4l2_req_media-*.patch)"
tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

run() { # name, sanitizers: prints the buffers left open
  gcc -std=gnu11 -g -O1 -w "-fsanitize=$2" -I"${tmp}/$1/libavcodec" -I"${src}" \
    "${repo}/tools/tern/tests/ffmpeg-hevc-close.c" \
    "${tmp}/$1"/libavcodec/{v4l2_req_dmabufs,v4l2_req_pollqueue,weak_link}.c \
    -lpthread -o "${tmp}/$1/test"
  ASAN_OPTIONS=detect_leaks=0 "${tmp}/$1/test" >"${tmp}/$1/out" 2>&1 || true
  if grep -qE 'Sanitizer|runtime error' "${tmp}/$1/out"; then
    cat "${tmp}/$1/out" >&2
    exit 1
  fi
  awk '/buffers left/ { n += $(NF - 2); c++ } END { if (c != 10) exit 1; print n }' "${tmp}/$1/out"
}

for name in with without; do
  mkdir -p "${tmp}/${name}/libavcodec"
  cp "${src}"/libavcodec/{v4l2_req_*,weak_link}.[ch] "${tmp}/${name}/libavcodec/"
done
patch -s -R -p1 -d "${tmp}/without" <"${patch_file}"

failed=0
for sanitizers in address,undefined thread; do
  with="$(run with "${sanitizers}")"
  without="$(run without "${sanitizers}")"
  echo "${sanitizers}: ${with} left open with the patch, ${without} without"
  [ "${with}" -eq 0 ] && [ "${without}" -gt 0 ] || failed=1
done
[ "${failed}" -eq 0 ] && echo "ok" || { echo "FAILED" >&2; exit 1; }
