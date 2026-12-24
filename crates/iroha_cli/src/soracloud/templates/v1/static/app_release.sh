#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
{prelude}
{publisher}
exec "${IROHA_CMD[@]}" soracloud app release \
  --manifest "$SCRIPT_DIR/app_manifest.json" \
  "${PUBLISH_ARGS[@]}" \
  "$@"
