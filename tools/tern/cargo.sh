#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Cargo for developing tern-shell on this machine, with the Rust toolchain LibreELEC's build
# made (the build tree's toolchain/), run inside packages/tern/tern-shell/sources/ so that
# sources/.cargo/config.toml sends the output to the gitignored .work/tern-shell-target/.
# It doesn't run LibreELEC's scripts, so it works whatever layout they sit in.
#
#   tools/tern/cargo.sh test|check|build|run|doc|update|tree|fetch|metadata [args]
#                                     on this machine (x86_64), the toolchain's cargo
#   tools/tern/cargo.sh fmt [args]       rustfmt over the workspace (cargo fmt)
#   tools/tern/cargo.sh clippy [args]    clippy, for this machine
#   tools/tern/cargo.sh target-check|target-build|target-clippy [args]
#                                     for the Pi: aarch64-libreelec-linux-gnu, the same
#                                     linker, sysroot, pkg-config and RUSTFLAGS as the
#                                     tern-shell recipe (TERN_HW=1, TERN_SYSROOT);
#                                     links FFmpeg, libdrm and ALSA from the sysroot. Output in
#                                     .work/tern-shell-target/aarch64-libreelec-linux-gnu/
#   tools/tern/cargo.sh bindgen|target-bindgen <header> [args] [-- clang args]
#                                     the bindgen command (bindgen-cli:host), for this
#                                     machine or for the Pi (its sysroot's headers)
#   tools/tern/cargo.sh env              print the settings used (paths only)
#
# The build tree is build.Tern-RPi5.aarch64-*/ in the repository root, or TERN_BUILD_DIR.
# It needs rust:host and cargo:host built (the first `make package PKG=tern-shell` does it);
# the target commands also need ffmpeg, libdrm and alsa-lib in the sysroot (the same).
#
# fmt and clippy: LibreELEC's rust:host build also makes rustfmt and clippy for the same
# compiler (build/rust-*/build/x86_64-unknown-linux-gnu/stage2-tools-bin/) but doesn't
# install them. The first fmt or clippy copies them into the gitignored .work/rust-tools/,
# whose lib/ points at the toolchain's, after checking they were built for this rustc.
#
# bindgen (the crate, in a build script) finds libclang through LIBCLANG_PATH, set to the
# toolchain's (llvm:host builds clang), and clang's own headers through -resource-dir; for the
# Pi, clang also gets the target and the sysroot. The bindgen command (bindgen-cli:host, in
# the toolchain once built) needs the same: see docs/workflows/build.md.

set -e

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
sources="${repo}/packages/tern/tern-shell/sources"

TARGET_NAME="aarch64-libreelec-linux-gnu"
# config/options for DEVICE=RPi5 (projects/RPi/devices/RPi5/options, config/optimize)
TARGET_CPU="cortex-a76"
TARGET_CFLAGS="-march=armv8.2-a+crc+crypto -mabi=lp64 -Wno-psabi -mtune=cortex-a76 -mno-outline-atomics -Wall -pipe"

die() {
  echo "cargo.sh: $*" >&2
  exit 1
}

usage() {
  sed -n '10,24p' "$0" | sed 's/^# \{0,1\}//'
  exit "${1:-0}"
}

find_build() {
  local found

  if [ -n "${TERN_BUILD_DIR}" ]; then
    BUILD="$(cd "${TERN_BUILD_DIR}" && pwd)" || die "TERN_BUILD_DIR: no such directory"
  else
    found="$(find "${repo}" -maxdepth 1 -type d -name 'build.Tern-RPi5.aarch64-*' | sort)"
    [ -n "${found}" ] || die "no build.Tern-RPi5.aarch64-*/ in ${repo}: build tern-shell once"
    [ "$(echo "${found}" | wc -l)" = 1 ] ||
      die "several build trees in ${repo}: choose one with TERN_BUILD_DIR"
    BUILD="${found}"
  fi
  TOOLCHAIN="${BUILD}/toolchain"
  SYSROOT="${TOOLCHAIN}/${TARGET_NAME}/sysroot"
  [ -x "${TOOLCHAIN}/bin/cargo" ] && [ -x "${TOOLCHAIN}/bin/rustc" ] ||
    die "no cargo/rustc in ${TOOLCHAIN}/bin: build cargo:host first"
}

# the toolchain's cargo and rustc, its CARGO_HOME (crate cache and linkers), libclang
setup_common() {
  export CARGO="${TOOLCHAIN}/bin/cargo"
  export RUSTC="${TOOLCHAIN}/bin/rustc"
  export RUSTDOC="${TOOLCHAIN}/bin/rustdoc"
  export CARGO_HOME="${TOOLCHAIN}/cargo_home"
  # libclang finds no resource directory of its own (its stddef.h, limits.h): name it
  export LIBCLANG_PATH="${TOOLCHAIN}/lib"
  CLANG_RESOURCE_DIR="$(find "${TOOLCHAIN}/lib/clang" -mindepth 1 -maxdepth 1 -type d 2>/dev/null |
    sort | tail -n 1)"
  export BINDGEN_EXTRA_CLANG_ARGS="-resource-dir=${CLANG_RESOURCE_DIR}"
  export PATH="${repo}/.work/rust-tools/bin:${PATH}"
  unset CARGO_TARGET_DIR CARGO_BUILD_TARGET RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER
}

# this machine: its own C compiler and pkg-config (not the toolchain's, which looks in
# the toolchain only)
setup_host() {
  export PKG_CONFIG="/usr/bin/pkg-config"
  unset PKG_CONFIG_PATH PKG_CONFIG_LIBDIR PKG_CONFIG_SYSROOT_DIR
}

# the Pi, as scripts/build sets up a target package (config/functions: setup_toolchain
# target, setup_pkg_config_target) and the tern-shell recipe (RUSTFLAGS)
setup_target() {
  [ -x "${TOOLCHAIN}/bin/${TARGET_NAME}-gcc" ] || die "no ${TARGET_NAME}-gcc in the toolchain"
  [ -d "${TOOLCHAIN}/lib/rustlib/${TARGET_NAME}" ] || die "no Rust std for ${TARGET_NAME}"
  export RUSTFLAGS="-C target-cpu=${TARGET_CPU}"
  # the hardware path (cfg(tern_hw)): the build scripts compile the C files against the sysroot
  export TERN_HW=1
  export TERN_SYSROOT="${SYSROOT}"
  export CC="${TOOLCHAIN}/bin/${TARGET_NAME}-gcc"
  export CXX="${TOOLCHAIN}/bin/${TARGET_NAME}-g++"
  export AR="${TOOLCHAIN}/bin/${TARGET_NAME}-ar"
  export CFLAGS="${TARGET_CFLAGS} -O2"
  export CXXFLAGS="${TARGET_CFLAGS} -O2"
  export LDFLAGS="-Wl,--as-needed"
  export HOST_CC="${TOOLCHAIN}/bin/host-gcc"
  export HOST_CXX="${TOOLCHAIN}/bin/host-g++"
  export PKG_CONFIG="${TOOLCHAIN}/bin/pkg-config"
  export PKG_CONFIG_PATH=""
  export PKG_CONFIG_LIBDIR="${SYSROOT}/usr/lib/pkgconfig:${SYSROOT}/usr/share/pkgconfig"
  export PKG_CONFIG_SYSROOT_DIR="${SYSROOT}"
  export PKG_CONFIG_ALLOW_SYSTEM_CFLAGS=1
  export PKG_CONFIG_ALLOW_SYSTEM_LIBS=1
  export RUST_TARGET_PATH="${TOOLCHAIN}/lib/rustlib/"
  BINDGEN_EXTRA_CLANG_ARGS_aarch64_libreelec_linux_gnu="-resource-dir=${CLANG_RESOURCE_DIR}"
  BINDGEN_EXTRA_CLANG_ARGS_aarch64_libreelec_linux_gnu+=" --target=aarch64-linux-gnu --sysroot=${SYSROOT}"
  export BINDGEN_EXTRA_CLANG_ARGS_aarch64_libreelec_linux_gnu
}

# rustfmt and clippy built with LibreELEC's rustc, copied out of the rust build directory
setup_tools() {
  local tools="${repo}/.work/rust-tools"
  local stage driver f

  if [ ! -x "${tools}/bin/clippy-driver" ] || [ ! -x "${tools}/bin/rustfmt" ]; then
    stage="$(find "${BUILD}/build" -maxdepth 5 -type d \
      -path "*/rust-*/build/x86_64-unknown-linux-gnu/stage2-tools-bin" 2>/dev/null | head -n 1)"
    [ -n "${stage}" ] && [ -x "${stage}/clippy-driver" ] && [ -x "${stage}/rustfmt" ] ||
      die "no rustfmt/clippy-driver in the rust build directory (cleaned?): rebuild rust:host"
    mkdir -p "${tools}/bin"
    for f in rustfmt cargo-fmt clippy-driver cargo-clippy rust-analyzer; do
      [ -x "${stage}/${f}" ] && cp -f "${stage}/${f}" "${tools}/bin/"
    done
  fi
  ln -sfn "${TOOLCHAIN}/lib" "${tools}/lib"

  # built for this rustc: the compiler library it links must be the toolchain's
  driver="$(readelf -d "${tools}/bin/clippy-driver" | sed -n 's/.*\[\(librustc_driver-[^]]*\)\].*/\1/p')"
  [ -n "${driver}" ] && [ -f "${TOOLCHAIN}/lib/${driver}" ] || {
    rm -rf "${tools:?}/bin"
    die "rustfmt/clippy were built for another rustc; removed, run again after rust:host"
  }
}

cmd="$1"
[ -n "${cmd}" ] || usage 1
shift

case "${cmd}" in
  -h|--help|help)
    usage 0
    ;;
esac

find_build
setup_common

case "${cmd}" in
  bindgen|target-bindgen)
    # from the current directory, not sources/: header paths are the caller's
    [ -x "${TOOLCHAIN}/bin/bindgen" ] || die "no bindgen in the toolchain: build bindgen-cli:host"
    if [ "${cmd}" = target-bindgen ]; then
      setup_target
      export BINDGEN_EXTRA_CLANG_ARGS="${BINDGEN_EXTRA_CLANG_ARGS_aarch64_libreelec_linux_gnu}"
    fi
    exec "${TOOLCHAIN}/bin/bindgen" "$@"
    ;;
esac

cd "${sources}"

case "${cmd}" in
  test|check|build|run|doc|update|tree|fetch|metadata|generate-lockfile)
    setup_host
    exec "${CARGO}" "${cmd}" "$@"
    ;;
  fmt)
    setup_tools
    exec "${CARGO}" fmt "$@"
    ;;
  clippy)
    setup_tools
    setup_host
    exec "${CARGO}" clippy "$@"
    ;;
  target-check|target-build|target-clippy)
    [ "${cmd}" = target-clippy ] && setup_tools
    setup_target
    exec "${CARGO}" "${cmd#target-}" --target "${TARGET_NAME}" "$@"
    ;;
  env)
    setup_host
    echo "build tree: ${BUILD}"
    echo "cargo:      $("${CARGO}" -V)"
    echo "rustc:      $("${RUSTC}" -V)"
    echo "CARGO_HOME: ${CARGO_HOME}"
    echo "sources:    ${sources}"
    echo "target dir: $("${CARGO}" metadata --format-version 1 --no-deps 2>/dev/null |
      sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
    echo "Pi target:  ${TARGET_NAME}, sysroot ${SYSROOT}"
    ;;
  *)
    usage 1
    ;;
esac
