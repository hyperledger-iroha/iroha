#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
{prelude}
{publisher}
"$SCRIPT_DIR/doctor.sh"
exec "${IROHA_CMD[@]}" soracloud service deploy \
  --container "$SCRIPT_DIR/container_manifest.json" \
  --service "$SCRIPT_DIR/service_manifest.json" \
  --bundle-file "$SCRIPT_DIR/http-service/build/http-service.tgz" \
  "${PUBLISH_ARGS[@]}" \
  "$@"
