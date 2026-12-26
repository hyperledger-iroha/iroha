#!/bin/bash
# Local Apple Silicon simulator testing only. Never publish this Debug archive.
# Requires Python 3, Xcode, the offline aarch64-apple-ios-sim toolchain and
# the application's public wallet authority and trust signer.
set -euo pipefail
if [[ ${1:-} == --help ]]; then
    echo "Usage: scripts/build_norito_simulator.sh"
    echo "Set MOBILE_SDK_WALLET_RUNTIME_AUTHORITY and MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX."
    exit 0
fi
umask 077
cd "$(dirname "$0")/.."
: "${MOBILE_SDK_WALLET_RUNTIME_AUTHORITY:?select the wallet runtime authority}"
: "${MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX:?select its public signer}"
source scripts/norito_simulator_common.sh
# The Cargo output and installed framework belong to the same wallet selection.
lock_norito_simulator "$PWD" build
base="$PWD/target/norito-simulator"
export CARGO_TARGET_DIR="$base/cargo"
export CONNECT_NORITO_SOURCE_REVISION="$(git rev-parse HEAD)"
export IROHA_GIT_COMMIT_HASH="$CONNECT_NORITO_SOURCE_REVISION" VERGEN_GIT_SHA="$CONNECT_NORITO_SOURCE_REVISION"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 NORITO_SKIP_BINDINGS_SYNC=1
export IPHONEOS_DEPLOYMENT_TARGET=15.0 IPHONESIMULATOR_DEPLOYMENT_TARGET=15.0
export SDKROOT="$(xcrun --sdk iphonesimulator --show-sdk-path)"
build_started=$(python3 -c 'import time; print(time.time_ns())')
cargo rustc --locked --offline --jobs "${CARGO_BUILD_JOBS:-4}" -p connect_norito_bridge \
    --lib --crate-type staticlib --target aarch64-apple-ios-sim \
    --no-default-features --features privacy-production-enabled

stage=$(mktemp -d "$base/stage.XXXXXXXX")
out="$stage/NoritoBridge.xcframework"
destination="$base/NoritoBridge.xcframework"
installing=0
cleanup() {
    if (( installing )); then
        # Keep the previous framework intact even if restoring it fails.
        if [[ ! -e "$out" && -e "$destination" ]]; then
            mv "$destination" "$out" || return 1
        fi
        if [[ -e "$stage/previous" ]]; then
            mv "$stage/previous" "$destination" || return 1
        fi
    fi
    rm -rf "$stage"
}
trap cleanup EXIT
headers=crates/connect_norito_bridge/include
mkdir "$stage/Headers"
cp "$headers/"{NoritoBridge.h,connect_norito_bridge.h} "$stage/Headers/"
cp crates/connect_norito_bridge/module.modulemap.template "$stage/Headers/module.modulemap"
archive="$CARGO_TARGET_DIR/aarch64-apple-ios-sim/debug/libconnect_norito_bridge.a"
xcrun lipo "$archive" -verify_arch arm64
cp -c "$archive" "$stage/libNoritoBridge.a" || cp "$archive" "$stage/libNoritoBridge.a"
xcodebuild -create-xcframework -library "$stage/libNoritoBridge.a" \
    -headers "$stage/Headers" -output "$out"
python3 -I -B scripts/norito_simulator_provenance.py record --framework "$out" \
    --dep-info "${archive%.a}.d" --source-commit "$CONNECT_NORITO_SOURCE_REVISION" \
    --started-ns "$build_started"
installing=1
if [[ -e "$destination" ]]; then
    mv "$destination" "$stage/previous"
fi
mv "$out" "$destination"
check_norito_simulator "$PWD" 9<&-
installing=0
echo "Run Debug simulator builds through scripts/with_norito_simulator.sh xcodebuild ..."
