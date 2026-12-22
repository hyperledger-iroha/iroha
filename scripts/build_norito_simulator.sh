#!/bin/bash
# Local Apple Silicon simulator testing only. Never publish this Debug archive.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
: "${MOBILE_SDK_WALLET_RUNTIME_AUTHORITY:?select the wallet runtime authority}"
: "${MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX:?select its public signer}"
export CARGO_TARGET_DIR="$PWD/target/norito-simulator/cargo"
export CONNECT_NORITO_SOURCE_REVISION="$(git rev-parse HEAD)"
export IROHA_GIT_COMMIT_HASH="$CONNECT_NORITO_SOURCE_REVISION" VERGEN_GIT_SHA="$CONNECT_NORITO_SOURCE_REVISION"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 NORITO_SKIP_BINDINGS_SYNC=1
export IPHONEOS_DEPLOYMENT_TARGET=15.0 IPHONESIMULATOR_DEPLOYMENT_TARGET=15.0
export SDKROOT="$(xcrun --sdk iphonesimulator --show-sdk-path)"
cargo rustc --locked --offline --jobs "${CARGO_BUILD_JOBS:-4}" -p connect_norito_bridge \
    --lib --crate-type staticlib --target aarch64-apple-ios-sim \
    --no-default-features --features privacy-production-enabled

base="$PWD/target/norito-simulator"
stage=$(mktemp -d "$base/stage.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
headers=crates/connect_norito_bridge/include
mkdir "$stage/Headers"
cp "$headers/"{NoritoBridge.h,connect_norito_bridge.h} "$stage/Headers/"
printf '%s\n' 'module NoritoBridge {' '  header "connect_norito_bridge.h"' '  export *' '}' > "$stage/Headers/module.modulemap"
archive="$CARGO_TARGET_DIR/aarch64-apple-ios-sim/debug/libconnect_norito_bridge.a"
xcrun lipo "$archive" -verify_arch arm64
cp -c "$archive" "$stage/libNoritoBridge.a" || cp "$archive" "$stage/libNoritoBridge.a"
out="$stage/NoritoBridge.xcframework"
xcodebuild -create-xcframework -library "$stage/libNoritoBridge.a" \
    -headers "$stage/Headers" -output "$out"
python3 - "$out" "$CONNECT_NORITO_SOURCE_REVISION" <<'PY'
import hashlib
import json
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
lib = root / 'ios-arm64-simulator'
header = (lib / 'Headers/connect_norito_bridge.h').read_text()
abi = re.search(r'^#define CONNECT_NORITO_BRIDGE_ABI_VERSION (\d+)$', header, re.M)
if not abi:
    raise SystemExit("Missing bridge ABI declaration")
with (lib / 'libNoritoBridge.a').open('rb') as stream:
    digest = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b''):
        digest.update(chunk)
(root / 'NoritoBridge.artifacts.json').write_text(json.dumps({
    'artifact_scope': 'local-ios-simulator-debug',
    'native_bridge_abi_version': int(abi[1]),
    'source_commit': sys.argv[2],
    'archive_sha256': digest.hexdigest(),
}, indent=2) + '\n')
PY
destination="$base/NoritoBridge.xcframework"
if [[ -e "$destination" ]]; then
    mv "$destination" "$stage/previous"
fi
if ! mv "$out" "$destination"; then
    if [[ -d "$stage/previous" ]]; then mv "$stage/previous" "$destination"; fi
    exit 1
fi
echo "Use MOBILE_SDK_IOS_SIMULATOR_DEBUG=1 for Debug iOS Simulator builds."
