#!/bin/bash
# Validate the local Debug bridge before every consumer invocation. SwiftPM's
# manifest cache does not track the archive, headers or the checkout's HEAD.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
export MOBILE_SDK_IOS_SIMULATOR_DEBUG=1
# The producer exports the simulator SDK, but manifests compile for macOS.
(unset SDKROOT; swift package --package-path "$root/IrohaSwift" --manifest-cache none dump-package >/dev/null)
# The manifest cannot see native source edits or a different wallet selection.
python3 -I -B "$root/scripts/norito_simulator_provenance.py" verify
if (( $# )); then
    exec "$@"
fi
