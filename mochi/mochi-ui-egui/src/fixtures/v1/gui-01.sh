#!/bin/sh
set -e
SCRIPT_DIR="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
printf '%s\n' "$@" >> "$SCRIPT_DIR/kagami_cli_override.log"
if [ "$1" = "--version" ]; then
  echo "kagami-stub iroha3"
  exit 0
fi
cat <<'JSON'
{"chain":"00000000-0000-0000-0000-000000000000","ivm_dir":".","consensus_mode":"Permissioned","transactions":[{"instructions":[]}]}
JSON
