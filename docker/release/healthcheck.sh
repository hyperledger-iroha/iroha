#!/usr/bin/env bash
# Health probe for the Iroha runtime container.
#
# Contract (readiness): the node is healthy only when /healthcheck
# returns HTTP 200 AND the JSON body reports "status":true, i.e. the
# ordering gate keeps advancing rounds. While the node is starting the
# field is null/false and this probe fails — callers should treat that
# as "not ready", not "dead". A dead or unreachable endpoint also fails.
#
# IROHA_HEALTHCHECK_PORT overrides the default port 50508.
set -u

ready_response() {
  local line
  IFS= read -r line && [[ $line =~ ^HTTP/1\.[01]\ 200([[:space:]]|$) ]] || return 1
  while IFS= read -r line; do
    if [[ -z "$line" || "$line" == $'\r' ]]; then
      jq -se 'length == 1 and (.[0].status == true)' >/dev/null
      return
    fi
  done
  return 1
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  exec 3<>"/dev/tcp/127.0.0.1/${IROHA_HEALTHCHECK_PORT:-50508}" || exit 1
  printf 'GET /healthcheck HTTP/1.0\r\n\r\n' >&3 || exit 1
  ready_response <&3
fi
