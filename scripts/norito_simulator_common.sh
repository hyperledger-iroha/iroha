# Shared by the local Debug simulator builder and wrapper. Requires Python 3,
# SwiftPM and the repository's scripts/norito_simulator_provenance.py.
# Keep descriptor 9 open in the calling shell for the entire operation.
lock_norito_simulator() {
    local base="$1/target/norito-simulator"
    mkdir -p "$base"
    # flock follows this open directory description back to the parent shell.
    # Do not replace the directory or unlink a lock file between invocations.
    exec 9<"$base"
    python3 -I -S - "$2" <<'PY'
import fcntl
import sys

mode = {"build": fcntl.LOCK_EX, "consume": fcntl.LOCK_SH}[sys.argv[1]]
try:
    fcntl.flock(9, mode | fcntl.LOCK_NB)
except BlockingIOError:
    sys.exit("error: simulator bridge is in use. Retry after the current build or consumer exits.")
PY
}

# Called with the producer or consumer lock already held. SwiftPM's manifest
# cache does not track the archive, headers or the checkout's HEAD.
check_norito_simulator() {
    export MOBILE_SDK_IOS_SIMULATOR_DEBUG=1
    # The producer exports the simulator SDK, but manifests compile for macOS.
    (unset SDKROOT; swift package --package-path "$1/IrohaSwift" --manifest-cache none dump-package >/dev/null)
    # The manifest cannot see native source edits or a different wallet selection.
    python3 -I -B "$1/scripts/norito_simulator_provenance.py" verify
}
