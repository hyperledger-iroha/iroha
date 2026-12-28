#!/bin/bash
set -euo pipefail

bin_kagami=(cargo run --release --bin kagami --)
bin_iroha=(cargo run --release --bin iroha --)
if [[ -n "${BIN_KAGAMI:-}" ]]; then bin_kagami=("$BIN_KAGAMI"); fi
if [[ -n "${BIN_IROHA:-}" ]]; then bin_iroha=("$BIN_IROHA"); fi

compose_seed=Iroha
exit_code=0
update=0
if [[ "${1:-}" == "--update" ]]; then
    update=1
    shift
fi

generated=$(mktemp)
trap 'rm -f "$generated"' EXIT

do_check() {
    local target="$1"
    shift
    # Process substitution hides failed generators from diff. Check the producer
    # first so a failed or empty result can never pass or replace a fixture.
    if ! "$@" > "$generated" || [[ ! -s "$generated" ]]; then
        echo "[ERROR] Failed to generate $target" >&2
        return 1
    fi
    if [[ "$update" -eq 1 ]]; then
        cat "$generated" > "$target"
        echo "[UPDATED] $target"
    elif cmp -s "$generated" "$target"; then
        echo "[OK] $target is up to date"
    else
        echo "[DIFF] $target is out of date"
        echo "Run $0 --update $task to regenerate it."
        exit_code=1
    fi
}

do_check_docker() {
    local peers="$1" image="$2" target="$3"
    shift 3
    do_check "$target" "${bin_kagami[@]}" docker --peers "$peers" --seed "$compose_seed" \
        --healthcheck --config-dir ./defaults --image "$image" --print --out-file "$target" "$@"
}

case "${1:-}" in
    "all")
        tasks=(genesis schema cli-help docker-compose)
        ;;
    "genesis"|"schema"|"cli-help"|"docker-compose")
        tasks=("$1")
        ;;
    *)
        echo "Usage: $0 [--update] {all|genesis|schema|cli-help|docker-compose}"
        exit 2
        ;;
esac

for task in "${tasks[@]}"; do
    case "$task" in
        "genesis")
            # Match iroha_swarm's public test signer for the Compose fixtures.
            genesis_public_key=$("${bin_kagami[@]}" keys --compact --seed "${compose_seed}genesis" | sed -n '1p')
            do_check defaults/genesis.json "${bin_kagami[@]}" genesis generate --ivm-dir . \
                --genesis-public-key "$genesis_public_key"
            ;;
        "schema")
            do_check docs/source/references/schema.json "${bin_kagami[@]}" advanced schema
            ;;
        "cli-help")
            do_check crates/iroha_cli/CommandLineHelp.md "${bin_iroha[@]}" tools markdown-help
            do_check crates/iroha_kagami/CommandLineHelp.md "${bin_kagami[@]}" advanced markdown-help
            ;;
        "docker-compose")
            do_check_docker 1 hyperledger/iroha:local defaults/docker-compose.single.yml --build .
            do_check_docker 4 hyperledger/iroha:local defaults/docker-compose.local.yml --build .
            do_check_docker 4 hyperledger/iroha:dev defaults/docker-compose.yml
            ;;
    esac
done

exit "$exit_code"
