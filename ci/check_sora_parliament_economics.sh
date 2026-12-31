#!/usr/bin/env bash
# Deterministic P12 reference evidence. No credentials or running network needed.
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
case "$#" in
  0) ;;
  2) [[ "$1" == --gelephu-csv && -f "$2" ]] || {
    echo "expected --gelephu-csv and an existing purchasing study" >&2
    exit 2
  } ;;
  *) echo "usage: $0 [--gelephu-csv FILE]" >&2; exit 2 ;;
esac

# A failed replay must leave the last complete local report intact.
readonly output=dist/parliament-economics
mkdir -p "$output"
scratch=$(mktemp -d "$output/.reports.XXXXXXXX")
trap 'rm -f -- "$scratch/stress.json" "$scratch/pilot.json"; rmdir -- "$scratch"' EXIT

python3 -B pytests/test_parliament_economics.py "$@"
python3 -B pytests/test_parliament_civic_examples.py
python3 -B pytests/test_parliament_decision_examples.py
python3 -B pytests/test_parliament_reserve_examples.py
python3 -B pytests/test_parliament_economic_wire.py
python3 -B pytests/test_parliament_pilot.py
python3 -B pytests/test_parliament_funded_ledger.py
python3 -B pytests/test_parliament_stress.py
python3 -B pytests/test_parliament_economic_evidence.py
# The SDKs consume these exact signed-read response frames, including the
# deliberately mismatched subjects. Check the Rust projection before publishing.
cargo run --locked -p iroha_data_model --example economic_read_vectors -- --check
python3 -B scripts/parliament_pilot.py > "$scratch/pilot.json"
python3 -B scripts/parliament_stress.py "$@" > "$scratch/stress.json"

mv -- "$scratch/pilot.json" "$output/pilot.json"
# Preserve the independently pinned archive result across self-contained runs.
if [[ $# == 0 ]]; then
  mv -- "$scratch/stress.json" "$output/synthetic.json"
  echo "Synthetic scenarios and G04 vectors complete. The full study report needs the pinned CSV."
else
  mv -- "$scratch/stress.json" "$output/stress.json"
  echo "Synthetic scenarios and archived G04 replay complete."
fi
echo "Reference reports in $output. Qualification also requires native and network evidence."
