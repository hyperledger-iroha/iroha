#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/../../docker/release/healthcheck.sh"
response() {
  printf 'HTTP/1.0 %s Test\r\nX-Note: "status":true\r\n\r\n%s' "$1" "$2" | ready_response
}
response 200 '{ "status" : true }'
for body in '{"status":null}' '{"status":false}' '{"other":{"status":true}}' 'not-json'; do
  if response 200 "$body"; then echo "Incorrectly ready: $body" >&2; exit 1; fi
done
if response 503 '{"status":true}'; then echo "Incorrectly ready: 503" >&2; exit 1; fi
