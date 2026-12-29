#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
__SORACLOUD_TEMPLATE_PRELUDE_DISPLAY__

(
  cd "$SCRIPT_DIR/http-service"
  ./build.sh
)

"${IROHA_CMD[@]}" soracloud service sync-manifests \
  --container "$SCRIPT_DIR/container_manifest.json" \
  --service "$SCRIPT_DIR/service_manifest.json" \
  --bundle-file "$SCRIPT_DIR/http-service/build/__SORACLOUD_TEMPLATE_BUNDLE_NAME_DISPLAY__"
