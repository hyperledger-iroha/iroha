#!/usr/bin/env bash
# Verify the three development snapshots, then run four validators from the
# candidate's own signed localnet. Requires a local Linux image, Docker Compose
# v2 and a Docker daemon with access to RUNNER_TEMP (or TMPDIR). No pulls,
# pushes or builds. The temporary bundle and Compose project belong to this run.
set -euo pipefail
umask 077

usage() {
  echo 'Usage: scripts/check_docker_compose.sh <local-candidate-image>'
}
case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  ""|-*) usage >&2; exit 2 ;;
esac
[[ $# == 1 ]] || { usage >&2; exit 2; }
image="$1"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
scratch="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/iroha-compose.XXXXXXXX")"
scratch="$(cd "$scratch" && pwd -P)"
project="$(basename "$scratch" | tr '[:upper:].' '[:lower:]-')"
owner="$(id -u):$(id -g)"
compose=(docker compose -p "$project" -f "$scratch/compose.yml" -f "$scratch/owner.yml")
started=false

cleanup() {
  local result=$?
  if [[ "$started" == true ]]; then
    if (( result != 0 )); then
      "${compose[@]}" logs --tail=100 >&2 || true
    fi
    "${compose[@]}" down --volumes --remove-orphans || result=1
  fi
  rm -rf -- "$scratch"
  exit "$result"
}
trap cleanup EXIT

kagami() {
  docker run --rm --pull=never --network none --user "$owner" \
    --mount "type=bind,src=$scratch,dst=/work" --entrypoint kagami "$image" "$@"
}

kagami localnet generate --peers 4 --out-dir /work/localnet >/dev/null
bundle="$scratch/localnet"
for artifact in genesis.public_key genesis.expected_hash genesis.signed.nrt peer{0..3}.toml; do
  [[ -s "$bundle/$artifact" ]] || { echo "Missing $artifact in localnet bundle" >&2; exit 1; }
done

# Seeded manifests are relocatable development examples. Reproduce their
# exact bytes and check all their required file inputs with Compose. Their
# public demo identities must never substitute for the prepared validator set.
mkdir "$scratch/defaults"
export IROHA_GENESIS_SIGNED_FILE="$bundle/genesis.signed.nrt"
export IROHA_GENESIS_PUBLIC_KEY_FILE="$bundle/genesis.public_key"
export IROHA_GENESIS_EXPECTED_HASH_FILE="$bundle/genesis.expected_hash"
for i in {0..3}; do
  export "IROHA_PEER${i}_CONFIG_FILE=$bundle/peer$i.toml"
done
for example in docker-compose.single.yml docker-compose.local.yml docker-compose.yml; do
  args=(--image hyperledger/iroha:local --build /work)
  if [[ "$example" == docker-compose.yml ]]; then
    args=(--image hyperledger/iroha:dev)
  fi
  kagami docker --peers 4 --seed Iroha --healthcheck --config-dir /work/localnet \
    --out-file "/work/defaults/$example" "${args[@]}" --print >"$scratch/rendered.yml"
  cmp "$scratch/rendered.yml" "$root/defaults/$example"
  docker compose -f "$root/defaults/$example" config --quiet
done

# Use the same image for rendering and launch. Prepared mode verifies the
# roster, mounts each node directory and consumes each fresh-key token once.
kagami docker --peers 4 --healthcheck --config-dir /work/localnet \
  --image "$image" --out-file /work/compose.yml
# File binds preserve host ownership. Run as the generating UID and provide
# writable per-container scratch for materializing the public policy assets.
{
  echo 'services:'
  for i in {0..3}; do
    printf '  irohad%s:\n    user: "%s"\n' "$i" "$owner"
    printf '    tmpfs:\n      - /config/runtime:uid=%s,gid=%s,mode=0700\n' "$(id -u)" "$(id -g)"
  done
} > "$scratch/owner.yml"
"${compose[@]}" config --quiet
started=true
"${compose[@]}" up --no-build --pull never --wait --wait-timeout 180
