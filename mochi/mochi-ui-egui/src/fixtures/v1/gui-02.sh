#!/bin/sh
set -e
if [ "$1" = "--version" ]; then
  echo "kagami-stub iroha3"
  exit 0
fi
if [ "$1" = "verify" ]; then
  exit 0
fi
if [ "$1" = "genesis" ] && [ "$2" = "generate" ]; then
  LOG_FILE="${MOCHI_TEST_KAGAMI_LOG:-}"
  if [ -n "$LOG_FILE" ]; then
    printf '%s\n' "$@" >> "$LOG_FILE"
  fi
  cat <<'JSON'
{"chain":"00000000-0000-0000-0000-000000000000","ivm_dir":".","consensus_mode":"Permissioned","transactions":[{"instructions":[]}]}
JSON
else
  printf 'unexpected invocation: %s\n' "$0 $*" >&2
  exit 1
fi
