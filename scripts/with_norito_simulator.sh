#!/bin/bash
# Check the local Debug bridge before every consumer. Requires Python 3 and Xcode.
set -euo pipefail
if [[ ${1:-} == --help ]]; then
    echo "Usage: scripts/with_norito_simulator.sh [COMMAND [ARG ...]]"
    exit 0
fi
root=$(cd "$(dirname "$0")/.." && pwd -P)
source "$root/scripts/norito_simulator_common.sh"
lock_norito_simulator "$root" consume
check_norito_simulator "$root" 9<&-
if (( $# )); then
    # The shell owns the lock until the command finishes. Prevent background
    # processes started by Xcode from keeping it beyond that point.
    "$@" 9<&-
fi
