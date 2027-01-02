#!/usr/bin/env bash
# Pack the unattended relayer for a server: one JavaScript file that needs only Node.js 22 or later, its
# service for systemd, an example of the settings, and the look for changes of Solana with its alarm.
#
#   SCCP_NODE_ROOT=/…/package.json pack-relayer.sh <directory>
#
# @solana/web3.js, @noble/hashes and esbuild have to be installed beside that package.json, in the versions below. The same
# source then gives the same file everywhere, whatever directory it is packed in.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
target="${1:?name the directory to write to}"
modules="$(cd "$(dirname "${SCCP_NODE_ROOT:?name a package.json beside the packages}")/node_modules" && pwd)"
for wanted in esbuild@0.27.3 @solana/web3.js@1.98.4 @noble/hashes@1.8.0; do
  found="$(node -p 'JSON.parse(fs.readFileSync(process.argv[1])).version' "$modules/${wanted%@*}/package.json")"
  [ "$found" = "${wanted##*@}" ] || { echo "$wanted is needed, but $found is installed" >&2; exit 1; }
done
mkdir -p "$target"
target="$(cd "$target" && pwd)"
# The file names its modules by their paths, which must not tell where they are on this computer.
work="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$work"' EXIT
ln -s "$here/client" "$work/client"
ln -s "$modules" "$work/node_modules"
cd "$work"
"$modules/.bin/esbuild" --bundle --platform=node --format=esm --target=node22 --log-level=warning --preserve-symlinks \
  --external:bufferutil --external:utf-8-validate \
  --banner:js='import { createRequire as nodeRequire } from "node:module"; const require = nodeRequire(import.meta.url);' \
  --outfile="$target/relayer.mjs" --sourcefile=relayer.mjs --loader=js <<'JS'
import { readFileSync } from 'node:fs'
import * as web3 from '@solana/web3.js'
import { keccak_256 } from '@noble/hashes/sha3'
import { readSettings, run } from './client/run.mjs'
await run(readSettings(readFileSync(process.argv[2], 'utf8')), { web3, keccak_256 })
process.exit(0)
JS
cp "$here/scripts/watch-gates.mjs" "$here/scripts/watch-relayer.mjs" "$here/scripts/alarm.mjs" "$here"/service/* "$target/"
cd "$target"
shasum -a 256 relayer.mjs watch-gates.mjs watch-relayer.mjs alarm.mjs $(cd "$here/service" && ls) | tee SHA256SUMS
