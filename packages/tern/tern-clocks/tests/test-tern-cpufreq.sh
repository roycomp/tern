#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Checks tern-cpufreq against a fake sysfs tree:
# sh packages/tern/tern-clocks/tests/test-tern-cpufreq.sh
here=$(cd "$(dirname "$0")" && pwd)
tool="${here}/../scripts/tern-cpufreq"
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "${tmp}"' EXIT
fail=0
n=0
check() {
  n=$((n + 1))
  [ "$2" = "$3" ] && return
  echo "FAIL $1: got '$2', want '$3'"
  fail=1
}

mk() { # mk <root> <governor>
  mkdir -p "$1/devices/system/cpu/cpu0/cpufreq" "$1/devices/system/cpu/cpufreq/ondemand"
  echo "$2" >"$1/devices/system/cpu/cpu0/cpufreq/scaling_governor"
  for f in up_threshold sampling_rate sampling_down_factor io_is_busy; do
    echo old >"$1/devices/system/cpu/cpufreq/ondemand/$f"
  done
}

# ondemand: the two values set, the others untouched, status 0
mk "${tmp}/a" ondemand
TERN_CPUFREQ_SYS="${tmp}/a" sh "${tool}" >/dev/null; check status $? 0
od="${tmp}/a/devices/system/cpu/cpufreq/ondemand"
check up_threshold "$(cat "${od}/up_threshold")" 25
check sampling_rate "$(cat "${od}/sampling_rate")" 10000
check sampling_down_factor "$(cat "${od}/sampling_down_factor")" old
check io_is_busy "$(cat "${od}/io_is_busy")" old

# another governor: nothing written, status 0
mk "${tmp}/b" performance
TERN_CPUFREQ_SYS="${tmp}/b" sh "${tool}" >/dev/null; check status-gov $? 0
check untouched "$(cat "${tmp}/b/devices/system/cpu/cpufreq/ondemand/sampling_rate")" old

# no cpufreq at all, and a refused write (a directory in place of the file): status 0
mkdir -p "${tmp}/c"
TERN_CPUFREQ_SYS="${tmp}/c" sh "${tool}" >/dev/null; check status-none $? 0
mk "${tmp}/d" ondemand
rm "${tmp}/d/devices/system/cpu/cpufreq/ondemand/up_threshold"
mkdir "${tmp}/d/devices/system/cpu/cpufreq/ondemand/up_threshold"
TERN_CPUFREQ_SYS="${tmp}/d" sh "${tool}" >/dev/null; check status-refused $? 0
od="${tmp}/d/devices/system/cpu/cpufreq/ondemand"
check still-sets "$(cat "${od}/sampling_rate")" 10000

[ "${fail}" -eq 0 ] && echo "all ${n} checks passed"
exit "${fail}"
