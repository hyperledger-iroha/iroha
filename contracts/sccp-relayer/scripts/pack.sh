#!/usr/bin/env bash
# Pack the relayer of the bridges to TON and Ethereum Sepolia for a server: its files and those that it shares with the relayer
# of the Solana bridge, with the services for systemd and examples of the settings. It needs only Node.js 22 or later.
#
#   pack.sh <directory>
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
target="${1:?name the directory to write to}"
mkdir -p "$target"
target="$(cd "$target" && pwd)"
[ -z "$(ls -A "$target")" ] || { echo "$target is not empty" >&2; exit 1; }
cd "$here"
files=(sccp-relayer/{client,scripts}/*.mjs solana/sccp/client/*.mjs solana/sccp/scripts/alarm.mjs)
for file in "${files[@]}"; do
  mkdir -p "$target/$(dirname "$file")"
  cp "$file" "$target/$file"
done
cp -R sccp-relayer/service "$target/service"
cd "$target"
find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs shasum -a 256 | tee SHA256SUMS
