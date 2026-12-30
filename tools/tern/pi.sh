#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Reach a Pi running Tern over SSH as root, with Tern's default password (ROOT_PASSWORD in
# distributions/Tern/options), without sshpass: OpenSSH asks this script for it through
# SSH_ASKPASS. The host comes from TERN_HOST; nothing about it is kept in the repo.
#
#   TERN_HOST=<address> tools/tern/pi.sh ssh '<command>'   run a command, print its output
#   TERN_HOST=<address> tools/tern/pi.sh gate <file.tar>   run the pre-install gate on an
#                                                          update (reads the box, writes
#                                                          nothing there)
#   TERN_HOST=<address> tools/tern/pi.sh update [--force] <file.tar>
#                                                          run the gate, and only if every
#                                                          check passes copy the update to
#                                                          /storage/.update/ and reboot,
#                                                          which installs it; then wait for
#                                                          SSH and tern-shell and report
#   TERN_HOST=<address> tools/tern/pi.sh update --later <file.tar>
#                                                          the same gate and checked copy, but
#                                                          no reboot: the box installs it when
#                                                          the user next restarts it. Copied
#                                                          slowly: a film may be playing
#   TERN_HOST=<address> tools/tern/pi.sh forget            forget the Pi's host key (after
#                                                          a fresh flash changed it)
#
# The gate (tools/tern/update-gate.py, docs/decisions/0019-update-gate.md) refuses an update
# that could leave the box without SSH or a working boot. --force asks for a typed confirmation
# on the terminal (never a script's input) and cannot override a damaged package.
#
# A key of this machine's (~/.ssh, the agent) is tried first, for a Pi with it in root's
# authorized_keys; then the password. A password set on the Pi other than Tern's default goes
# in TERN_PASSWORD. Host keys are
# kept in their own file, apart from ~/.ssh/known_hosts: a fresh flash changes them.

set -e

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"

# OpenSSH runs SSH_ASKPASS with the prompt as its only argument: answer with the password.
if [ -n "${TERN_ASKPASS}" ]; then
  if [ -n "${TERN_PASSWORD}" ]; then
    printf '%s\n' "${TERN_PASSWORD}"
  else
    sed -n 's/^ *ROOT_PASSWORD="\(.*\)"$/\1/p' "${repo}/distributions/Tern/options" |
      head -n 1
  fi
  exit 0
fi

[ -n "${TERN_HOST}" ] || { echo "pi.sh: set TERN_HOST to the Pi's address" >&2; exit 1; }

hosts="${XDG_CACHE_HOME:-${HOME}/.cache}/tern/known_hosts"
mkdir -p "$(dirname "${hosts}")"

export SSH_ASKPASS="${here}/pi.sh"
export SSH_ASKPASS_REQUIRE=force
export TERN_ASKPASS=1
opts=(
  -o "UserKnownHostsFile=${hosts}"
  -o StrictHostKeyChecking=accept-new
  -o ConnectTimeout=10
  -o PreferredAuthentications=publickey,password,keyboard-interactive
)


cache="${XDG_CACHE_HOME:-${HOME}/.cache}/tern"
poll="${TERN_UPDATE_POLL:-5}"            # seconds between looks at the box
boot_timeout="${TERN_UPDATE_TIMEOUT:-900}" # seconds to wait for SSH after the reboot
shell_timeout="${TERN_UPDATE_SHELL_TIMEOUT:-120}" # then for tern-shell to be active
down_timeout="${TERN_UPDATE_DOWN_TIMEOUT:-180}" # seconds for the box to go down for the reboot
later_kbits=40000 # --later's copy, in kbit/s: 5 MB/s, so the card's writes don't pile up

# the box's facts, read-only: what the gate compares the update with
box_facts() {
  ssh "${opts[@]}" "root@${TERN_HOST}" '
    k=/flash/kernel.img; [ -f $k ] || k=/flash/KERNEL
    echo "kernel_md5=$(md5sum $k | cut -d" " -f1)"
    echo "system_md5=$(md5sum /flash/SYSTEM | cut -d" " -f1)"
    echo "update_dir=$(ls -A /storage/.update 2>/dev/null | tr "\n" "," | sed "s/,$//")"
    echo "storage_free_kb=$(df -k /storage | awk "NR==2{print \$4}")"
    echo "version=$(. /etc/os-release; echo $VERSION)"
    echo "tern_shell=$(systemctl is-active tern-shell)"'
}

# the reference of the running system (its file list, os-release, users): from the cache,
# or made by reading /flash/SYSTEM over SSH once
box_reference() {
  local md5="$1" dir="${cache}/known-good/$1" tmp
  if [ ! -f "${dir}/listing.lls" ]; then
    echo "pi.sh: reading the running system from the box (read-only) for the comparison" >&2
    tmp="$(mktemp -d)"
    if ! ssh "${opts[@]}" "root@${TERN_HOST}" 'cat /flash/SYSTEM' >"${tmp}/SYSTEM" ||
       [ "$(md5sum <"${tmp}/SYSTEM" | cut -d' ' -f1)" != "${md5}" ] ||
       ! python3 -I -B "${here}/update-gate.py" make-reference "${tmp}/SYSTEM" "${tmp}/ref"; then
      rm -rf "${tmp}"
      echo "pi.sh: can't read the running system from the box: no update" >&2
      return 1
    fi
    mkdir -p "${cache}/known-good"
    mv "${tmp}/ref" "${dir}"
    rm -rf "${tmp}"
  fi
  printf '%s\n' "${dir}"
}

# gate_run <tar> check|update: the gate, then (for update) the install
gate_run() {
  local tar="$1" mode="$2" facts ref work rc name sha want
  [ -f "${tar}" ] || { echo "pi.sh: no such file: ${tar}" >&2; exit 1; }
  case "${tar}" in
    *.tar) ;;
    *) echo "pi.sh: an update is the image's .tar" >&2; exit 1 ;;
  esac
  work="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${work}'" EXIT
  facts="${work}/box-info"
  box_facts >"${facts}" || { echo "pi.sh: can't read the box: no update" >&2; exit 1; }
  ref="$(box_reference "$(sed -n 's/^system_md5=//p' "${facts}")")" || exit 1
  rc=0
  python3 -I -B "${here}/update-gate.py" check "${tar}" --reference "${ref}" \
    --box-info "${facts}" --save-candidate "${work}/candidate" || rc=$?
  if [ "${rc}" -ne 0 ]; then
    if [ "${mode}" = update ] && [ "${rc}" -eq 1 ] && [ -n "${force}" ]; then
      confirm_force || exit 1
    else
      echo "pi.sh: the gate refuses this update; nothing was copied to the box" >&2
      exit 1
    fi
  fi
  [ "${mode}" = update ] || return 0

  name="$(basename "${tar}")"
  sha="$(sha256sum "${tar}" | cut -d' ' -f1)"
  # a hidden, not-.tar name until the copy is checked: the initramfs only looks at *.tar
  scp "${opts[@]}" ${later:+-l "${later_kbits}"} "${tar}" \
    "root@${TERN_HOST}:/storage/.update/.${name}.part" || {
    ssh "${opts[@]}" "root@${TERN_HOST}" "rm -f '/storage/.update/.${name}.part'" || true
    echo "pi.sh: the copy failed; the box is as it was" >&2
    exit 1
  }
  want="$(ssh "${opts[@]}" "root@${TERN_HOST}" "sha256sum '/storage/.update/.${name}.part'" | cut -d' ' -f1)"
  if [ "${want}" != "${sha}" ]; then
    ssh "${opts[@]}" "root@${TERN_HOST}" "rm -f '/storage/.update/.${name}.part'" || true
    echo "pi.sh: the copy on the box has another sha256 than the file here; removed it, not rebooting" >&2
    exit 1
  fi
  ssh "${opts[@]}" "root@${TERN_HOST}" \
    "mv '/storage/.update/.${name}.part' '/storage/.update/${name}' && sync" || {
    echo "pi.sh: couldn't put the update in place; not rebooting" >&2
    exit 1
  }
  if [ -n "${later}" ]; then
    echo "pi.sh: ${name} copied and checked; NOT rebooting: the Pi installs it at its next restart"
    return 0
  fi
  ssh "${opts[@]}" "root@${TERN_HOST}" 'sync; (sleep 2; reboot) >/dev/null 2>&1 </dev/null &'
  echo "pi.sh: ${name} copied and checked; the Pi is rebooting to install it"
  wait_for_box "${work}/candidate" "${facts}" "${name}"
}

# the typed confirmation: read from the terminal, never from a pipe or a script
confirm_force() {
  local phrase="OVERRIDE THE GATE AND RISK AN UNREACHABLE BOX" answer=""
  echo "pi.sh: --force overrides the gate: if this update leaves the box without SSH or a" >&2
  echo "pi.sh: working boot, only a fresh flash brings it back." >&2
  if ! { exec 3</dev/tty; } 2>/dev/null; then
    echo "pi.sh: --force needs a terminal to type the confirmation on: refused" >&2
    return 1
  fi
  printf 'Type exactly: %s\n> ' "${phrase}" >&2
  IFS= read -r answer <&3 || true
  exec 3<&-
  [ "${answer}" = "${phrase}" ] || { echo "pi.sh: not confirmed: refused" >&2; return 1; }
}

# after the reboot: wait for the box to go down and come back with the new version, SSH
# answering and tern-shell active; only then is the image known-good
wait_for_box() {
  local candidate="$1" facts="$2" name="$3" want old start now state
  want="$(sed -n 's/^VERSION="\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "${candidate}/os-release")"
  old="$(sed -n 's/^version=//p' "${facts}")"
  start="${SECONDS}"
  echo "pi.sh: waiting for SSH (up to $((boot_timeout / 60)) min); expecting ${want}"
  # 1. it goes down (the reboot)
  while :; do
    sleep "${poll}"
    now="$(box_version)"
    [ -z "${now}" ] && break
    if [ $((SECONDS - start)) -gt "${down_timeout}" ]; then
      # the update must not be left to install at some later boot, unchecked by the wait here
      ssh "${opts[@]}" "root@${TERN_HOST}" "rm -f '/storage/.update/${name}' '/storage/.update/.${name}.part'" || true
      echo "pi.sh: the box is still up after ${down_timeout} s: it did not reboot (still ${now}); the copy was removed, nothing installed" >&2
      exit 6
    fi
  done
  # 2. it comes back, after the initramfs has applied the update
  while :; do
    now="$(box_version)"
    [ -n "${now}" ] && break
    if [ $((SECONDS - start)) -gt "${boot_timeout}" ]; then
      echo "pi.sh: NO SSH $((SECONDS - start)) s after the reboot. Do not install anything else." >&2
      echo "pi.sh: look at the box (power, network, screen) before anything else." >&2
      exit 3
    fi
    sleep "${poll}"
  done
  if [ "${now}" != "${want}" ]; then
    echo "pi.sh: SSH answers, but the box runs ${now} (was ${old}), not ${want}: the update was not applied" >&2
    exit 4
  fi
  # 3. tern-shell
  state=""
  start="${SECONDS}"
  while :; do
    state="$(ssh "${opts[@]}" "root@${TERN_HOST}" 'systemctl is-active tern-shell' 2>/dev/null)" || state=""
    [ "${state}" = active ] && break
    [ $((SECONDS - start)) -gt "${shell_timeout}" ] && break
    sleep "${poll}"
  done
  if [ "${state}" != active ]; then
    echo "pi.sh: ${want} runs and SSH answers, but tern-shell is '${state:-unknown}'; not recorded as known-good" >&2
    exit 5
  fi
  mkdir -p "${cache}/known-good"
  rm -rf "${cache}/known-good/$(cat "${candidate}/system.md5")"
  cp -r "${candidate}" "${cache}/known-good/$(cat "${candidate}/system.md5")"
  echo "pi.sh: OK: ${want} is running, SSH answers, tern-shell is active; recorded as known-good"
}

box_version() {
  ssh "${opts[@]}" "root@${TERN_HOST}" '. /etc/os-release; echo $VERSION' 2>/dev/null || true
}

case "$1" in
  ssh)
    shift
    exec ssh "${opts[@]}" "root@${TERN_HOST}" "$@"
    ;;
  gate)
    gate_run "$2" check
    ;;
  update)
    shift
    force=""
    later=""
    while :; do
      case "$1" in
        --force) force=1 ;;
        --later) later=1 ;;
        *) break ;;
      esac
      shift
    done
    gate_run "$1" update
    ;;
  forget)
    ssh-keygen -q -f "${hosts}" -R "${TERN_HOST}" >/dev/null 2>&1 || true
    echo "pi.sh: host key for ${TERN_HOST} forgotten"
    ;;
  *)
    sed -n '9,25p' "$0" >&2
    exit 1
    ;;
esac
