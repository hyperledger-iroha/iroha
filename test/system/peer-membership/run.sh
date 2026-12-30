#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
umask 077

build=$(realpath "${1:?usage: run.sh BUILD-DIR [compare-ports]}")
case ${2:-membership} in
  membership) ports=(10001) ;;
  compare-ports) ports=(50051 10001) ;;
  *) exit 2 ;;
esac
for bin in bin/{irohad,iroha-cli} test_bin/upgrade_probe; do test -x "$build/$bin"; done
here=$(dirname "$(realpath "$0")")
runtime=${RUNTIME_IMAGE:-ubuntu:26.04}
sdk=${SDK_IMAGE:-iroha-locust-test:latest}
suite=iroha-membership-$(cat /proc/sys/kernel/random/uuid)
root=$PWD/build/$suite
keys=$root/keys
mkdir -p "$keys" "$root/evidence"
echo "Evidence: $root/evidence"

finish_case() {
  local rc=$1 n cid
  for n in 0 1; do
    docker logs "$id-p$n" > "$evidence/peer$n.log" 2>&1
    if (( rc != 0 )); then tail -n 8 "$evidence/peer$n.log" >&2; fi
  done
  for cid in $(docker ps -aq --filter "label=iroha.membership=$id"); do
    docker rm -fv "$cid" >/dev/null
  done
  docker network rm "$id" >/dev/null
  rm -rf -- "$work"
  id=
}
cleanup() {
  local rc=$?
  trap - EXIT
  set +e
  if [[ -n $id ]]; then finish_case "$rc"; fi
  rm -rf -- "$keys"
  exit "$rc"
}
id=
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
run() {
  docker run --pull=never --network "${id:-none}" --label "iroha.membership=${id:-$suite}" \
    --user "$(id -u):$(id -g)" "$@"
}
{
  docker image inspect -f '{{.Id}}' "$runtime" "$sdk"
  sha256sum "$build"/bin/{irohad,iroha-cli} "$build/test_bin/upgrade_probe"
  run --rm -v "$build/bin/irohad:/irohad:ro" "$runtime" /irohad --version
  run --rm --entrypoint python "$sdk" -c 'from importlib.metadata import version; print("iroha SDK", version("iroha"))'
} | tee "$root/evidence/build.txt"
cli() {
  run --rm -w /keys -v "$keys:/keys" -v "$build/bin/iroha-cli:/cli:ro" \
    "$runtime" /cli "$@"
}
echo 'peer0:10001' > "$keys/peers"
cli --genesis_block --peers_address=peers --key_path=.
cli --new_account --account_name=node1

jq '.database.path="/data/rocks" | .max_proposal_size=1 | .vote_delay=100 |
    .proposal_creation_timeout=300 | del(.metrics,.healthcheck_port)' \
    "$here/../../../example/config.sample" > "$root/evidence/config0.json"
jq --arg k0 "$(<"$keys/node0.pub")" --arg k1 "$(<"$keys/node1.pub")" \
    '.initial_peers=[{address:"peer0:10001",public_key:$k0},
                     {address:"peer1:10001",public_key:$k1}]' \
    "$root/evidence/config0.json" > "$root/evidence/config1.json"
start() {
  local n=$1
  run -d --name "$id-p$n" --network-alias "peer$n" -w /data \
    -v "$work/p$n:/data" -v "$keys:/keys:ro" \
    -v "$root/evidence/config$n.json:/config.json:ro" -v "$build/bin/irohad:/irohad:ro" \
    "$runtime" /irohad --config=/config.json --keypair_name="/keys/node$n" \
    --genesis_block=/keys/genesis.block >/dev/null
  for ((i=0; i<45; ++i)); do
    [[ $(docker inspect -f '{{.State.Running}}' "$id-p$n") == true ]] || return 1
    if docker exec "$id-p$n" bash -c 'exec 3<>/dev/tcp/localhost/50051' 2>/dev/null; then return; fi
    sleep 1
  done
  return 1
}
client() { timeout 25 docker exec "$id-sdk" python /client.py "$@"; }
probe() { timeout 12 docker exec "$id-probe" /probe "$1" "peer$2" 50051 "${@:3}"; }
snapshot() {
  local n=$1 height=$2 hash=$3 end=$((SECONDS + 45)) value
  while (( SECONDS < end )); do
    if value=$(probe snapshot "$n" "$height" 1.00 "$hash" 2>"$evidence/last-error"); then
      echo "peer$n: $value" | tee -a "$evidence/results" >&2
      echo "$value"; return
    fi
    sleep .5
  done
  cat "$evidence/last-error" >&2
  return 1
}

for port in "${ports[@]}"; do
  id=$suite-$port
  work=$root/data-$port
  evidence=$root/evidence/$port
  mkdir -p "$work"/{p0,p1} "$evidence"
  echo "AddPeer peer1:$port"
  docker network create --internal --label "iroha.membership=$id" "$id" >/dev/null
  run -d --name "$id-probe" -w /keys -v "$keys:/keys:ro" \
      -v "$build/test_bin/upgrade_probe:/probe:ro" "$runtime" sleep infinity >/dev/null
  run -d --name "$id-sdk" -w /keys -v "$keys:/keys:ro" \
      -v "$here/client.py:/client.py:ro" --entrypoint sleep "$sdk" infinity >/dev/null
  start 0
  seed=$(probe send 0 1)
  snapshot 0 2 "$seed" >/dev/null
  add=$(client add peer0 "$port")
  before=$(snapshot 0 3 "$add")
  start 1
  if [[ $port == 50051 ]]; then
    client genesis-tip peer1 | tee -a "$evidence/results"
    client pending peer0 | tee -a "$evidence/results"
    [[ $(snapshot 0 3 "$add") == "$before" ]]
    client genesis-tip peer1 | tee -a "$evidence/results"
  else
    caught_up=$(snapshot 1 3 "$add")
    [[ $before == "$caught_up" ]]
    asset=$(client create peer0)
    tip0=$(snapshot 0 4 "$asset")
    tip1=$(snapshot 1 4 "$asset")
    [[ $tip0 == "$tip1" ]]
    for n in 0 1; do client asset "peer$n" | tee -a "$evidence/results"; done
  fi
  finish_case 0
  if [[ $port == 50051 ]]; then
    grep -m1 -E 'Send votes bundle.*block=4,.*peer1:50051' "$evidence/peer0.log"
    grep -m1 -E 'Consensus/Network.*RPC failed: .*:50051' "$evidence/peer0.log"
    grep -m1 -E 'Vote with round .*block=4,.*votes in storage \[1/2\]' "$evidence/peer0.log"
  else
    read -r height hash _ <<< "$tip0"
    grep -m1 -E "Vote with round .*block=$height,.*$hash.*votes in storage \\[2/2\\]" \
      "$evidence/peer0.log"
  fi
done
