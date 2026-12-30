#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
umask 077

backend=${1:?usage: run.sh rocksdb|postgres BIN-DIR [unittest selector ...]}
case $backend in rocksdb|postgres) ;; *) exit 2 ;; esac
bin=$(realpath "${2:?missing candidate binary directory}")
shift 2
for name in irohad iroha-cli; do test -x "$bin/$name"; done
here=$(dirname "$(realpath "$0")")
runtime=${RUNTIME_IMAGE:-ubuntu:26.04}
client=${SDK_IMAGE:-iroha-locust-test:latest}
postgres=${POSTGRES_IMAGE:-postgres:16}
id=iroha-sdk-$(cat /proc/sys/kernel/random/uuid)
work=$PWD/$id
mkdir -m 700 "$work"

cleanup() {
  local rc=$?
  trap - EXIT
  set +e
  for cid in $(docker ps -aq --filter "label=iroha.sdk=$id"); do
    docker rm -fv "$cid" >/dev/null
  done
  docker network rm "$id" >/dev/null
  rm -rf -- "$work"
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
docker network create --internal --label "iroha.sdk=$id" "$id" >/dev/null
run=(docker run --pull=never --network "$id" --label "iroha.sdk=$id")
user="$(id -u):$(id -g)"
mkdir "$work/data" "$work/keys"
echo 'node:10001' > "$work/keys/peers"
"${run[@]}" --rm --user "$user" -w /keys -v "$work/keys:/keys" \
  -v "$bin/iroha-cli:/cli:ro" "$runtime" /cli --genesis_block --key_path=. \
  --peers_address=peers
database='{"type":"rocksdb","path":"/data/rocks"}'
if [[ $backend == postgres ]]; then
  "${run[@]}" -d --network-alias pg -e POSTGRES_PASSWORD=fixture "$postgres" >/dev/null
  pg=$(docker ps -q --filter "label=iroha.sdk=$id")
  ready=false
  for ((i=0; i<60; i++)); do
    if docker exec "$pg" pg_isready -h 127.0.0.1 -U postgres >/dev/null; then
      ready=true; break
    fi
    sleep 1
  done
  "$ready"
  database='{"type":"postgres","host":"pg","port":5432,"user":"postgres",
             "password":"fixture","working database":"ledger","maintenance database":"postgres"}'
fi
jq -n --argjson db "$database" '{database:$db, torii_port:50051, internal_port:10001,
  max_proposal_size:10, vote_delay:50, proposal_creation_timeout:250,
  stale_stream_max_rounds:20, mst_enable:true, mst_expiration_time:1}' > "$work/data/config"
node=$("${run[@]}" -d --network-alias node --user "$user" -w /data \
  -v "$work/data:/data" -v "$work/keys:/keys:ro" -v "$bin/irohad:/irohad:ro" \
  "$runtime" /irohad --config=config --genesis_block=/keys/genesis.block \
  --keypair_name=/keys/node0)
docker exec "$node" /irohad --version
sha256sum "$bin/irohad"
for ((i=0; i<60; i++)); do
  if docker exec "$node" bash -c 'exec 3<>/dev/tcp/127.0.0.1/50051' 2>/dev/null; then break; fi
  if [[ $(docker inspect -f '{{.State.Running}}' "$node") == false || $i == 59 ]]; then
    docker logs --tail 20 "$node" >&2
    exit 1
  fi
  sleep 1
done
"${run[@]}" --rm --user "$user" -w /keys -v "$work/keys:/keys:ro" \
  -v "$here/client.py:/client.py:ro" --entrypoint python "$client" -B /client.py -v "$@"
