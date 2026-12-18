#!/bin/bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Reach a Pi running Tern over SSH as root, with Tern's default password (ROOT_PASSWORD in
# distributions/Tern/options), without sshpass: OpenSSH asks this script for it through
# SSH_ASKPASS. The host comes from TERN_HOST; nothing about it is kept in the repo.
#
#   TERN_HOST=<address> tools/tern/pi.sh ssh '<command>'   run a command, print its output
#   TERN_HOST=<address> tools/tern/pi.sh update <file.tar> copy an update to
#                                                          /storage/.update/ and reboot,
#                                                          which installs it
#   TERN_HOST=<address> tools/tern/pi.sh forget            forget the Pi's host key (after
#                                                          a fresh flash changed it)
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

case "$1" in
  ssh)
    shift
    exec ssh "${opts[@]}" "root@${TERN_HOST}" "$@"
    ;;
  update)
    [ -f "$2" ] || { echo "pi.sh: no such update file: $2" >&2; exit 1; }
    case "$2" in
      *.tar) ;;
      *) echo "pi.sh: an update is the image's .tar" >&2; exit 1 ;;
    esac
    scp "${opts[@]}" "$2" "root@${TERN_HOST}:/storage/.update/"
    ssh "${opts[@]}" "root@${TERN_HOST}" \
      'sync; (sleep 2; reboot) >/dev/null 2>&1 </dev/null &'
    echo "pi.sh: $(basename "$2") copied; the Pi is rebooting to install it"
    ;;
  forget)
    ssh-keygen -q -f "${hosts}" -R "${TERN_HOST}" >/dev/null 2>&1 || true
    echo "pi.sh: host key for ${TERN_HOST} forgotten"
    ;;
  *)
    sed -n '9,14p' "$0" >&2
    exit 1
    ;;
esac
