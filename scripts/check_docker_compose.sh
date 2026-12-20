#!/usr/bin/env bash
# Prepare a four-validator project with the local image's own Kagami. The
# default CI run also checks the snapshots, starts the peers and tears down.
# Requires Compose v2 and Docker access to the project directory. No pulls,
# pushes or builds.
set -euo pipefail
unset CDPATH
umask 077

usage() {
  echo 'Usage: scripts/check_docker_compose.sh [--prepare <new-directory>] <local-candidate-image>'
  echo '  --prepare  Keep a private project ready for docker compose up, without starting it.'
}
prepare=""
case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  --prepare)
    [[ $# == 3 && -n "$2" ]] || { usage >&2; exit 2; }
    prepare="$2"
    [[ "$prepare" == /* ]] || prepare="$PWD/$prepare"
    shift 2
    ;;
esac
[[ $# == 1 && -n "$1" && "$1" != -* ]] || { usage >&2; exit 2; }
image="$1"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
compose=(docker compose)
if [[ -n "$prepare" ]]; then
  docker compose version >/dev/null
  mkdir -m 0700 -- "$prepare"
  scratch="$prepare"
  printf '*\n' > "$scratch/.gitignore"
else
  scratch="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/iroha-compose.XXXXXXXX")"
  compose+=(-p "$(basename "$scratch" | tr '[:upper:].' '[:lower:]-')")
fi
scratch="$(cd "$scratch" && pwd -P)"
owner="$(id -u):$(id -g)"
compose+=(-f "$scratch/compose.yml" -f "$scratch/compose.override.yml")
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
if [[ -z "$prepare" ]]; then
  trap cleanup EXIT
fi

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
if [[ -z "$prepare" ]]; then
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
fi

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
} > "$scratch/compose.override.yml"
"${compose[@]}" config --quiet
if [[ -n "$prepare" ]]; then
  printf 'Prepared a private four-validator project. Start it with\n  cd %q && docker compose up --no-build --pull never --wait --wait-timeout 180\n' "$scratch"
  exit 0
fi
started=true
"${compose[@]}" up --no-build --pull never --wait --wait-timeout 180
