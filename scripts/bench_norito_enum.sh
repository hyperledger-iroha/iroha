#!/usr/bin/env bash
set -euo pipefail

echo "Running Norito enum benches..."
# Enable Norito's internal enum fixtures.
FEATURES="bench-internal"
cargo bench -p norito --features "$FEATURES" --bench enum_packed_bench --features dev-tools -- --quiet || true
cargo bench -p norito --features "$FEATURES" --bench enum_ncb --features dev-tools -- --quiet || true
cargo bench -p norito --features "$FEATURES" --bench enum_indexed --features dev-tools -- --quiet || true
cargo bench -p norito --features "$FEATURES" --bench ncb_sink_vs_vec --features dev-tools -- --quiet || true
cargo bench -p norito --features "$FEATURES" --bench stream_maps --features dev-tools -- --quiet || true
cargo bench -p norito --features "$FEATURES" --bench stream_seq --features dev-tools -- --quiet || true

echo "Done. See target/criterion reports for details."
