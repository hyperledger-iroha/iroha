#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# A host gives the deployed version to the guest. Local runs use the manifest's version.
SORACLOUD_SERVICE_VERSION="$(node -p \
  'JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8")).service_version' \
  "$SCRIPT_DIR/{service_manifest}")"
export SORACLOUD_SERVICE_VERSION
export PORT="${PORT:-${SORACLOUD_HTTP_PORT:-8787}}"
exec node "$SCRIPT_DIR/app/server.mjs"
