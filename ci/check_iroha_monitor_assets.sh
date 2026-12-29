#!/usr/bin/env bash
# Compare a fresh fixed-clock render and its generator hashes with the docs.
# Requires Python 3 and Cargo, or MONITOR_BIN pointing at a built iroha_monitor.
set -euo pipefail
if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    echo 'Usage: [MONITOR_BIN=/path/to/iroha_monitor] ci/check_iroha_monitor_assets.sh'
    exit 0
fi

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
expected="${root}/specs/images/iroha_monitor_demo"
out=$(mktemp -d)
trap 'rm -rf "${out}"' EXIT

# Always refresh the default binary so a warm checkout cannot mask UI drift.
if [[ -z ${MONITOR_BIN:-} ]]; then
    cd "${root}"
    cargo build --locked -p iroha_monitor
    MONITOR_BIN="${CARGO_TARGET_DIR:-target}/debug/iroha_monitor"
fi
"${root}/scripts/iroha_monitor_demo.sh" --monitor-binary "${MONITOR_BIN}" --output-dir "${out}"

for name in iroha_monitor_demo_{overview,pipeline}.{svg,ans} manifest.json checksums.json; do
    if ! cmp -s "${expected}/${name}" "${out}/${name}"; then
        echo "Missing or changed monitor asset: ${name}" >&2
        if [[ ${name} == *.json ]]; then
            diff -u "${expected}/${name}" "${out}/${name}" || true
        fi
        echo 'Inspect the current render and run make monitor-screenshots to update the snapshots.' >&2
        exit 1
    fi
done

for name in iroha_monitor_demo_{overview,pipeline}.svg; do
    if ! grep -Fq "${name}" "${root}/specs/iroha_monitor.md"; then
        echo "specs/iroha_monitor.md must reference ${name}" >&2
        exit 1
    fi
done
echo '[check] iroha_monitor screenshots and generator hashes match'
