# Poseidon Benchmarks

This directory contains historical captures and tools for comparing new runs.

## Capturing Criterion results

From the repository root run `cargo bench -p ivm --bench bench_poseidon -- --save-baseline poseidon_local`.
The [benchmark](../../crates/ivm/benches/bench_poseidon.rs) exercises single
and batched calls for Poseidon2 and Poseidon6. Preserve the Criterion estimates
and the build and hardware details for comparisons. The baseline name alone
does not identify which backend handled the calls.

## Automated CUDA parity + throughput (xtask)

Use the dedicated xtask helper to capture scalar vs CUDA timings and parity checks in one run:

```bash
cargo xtask poseidon-cuda-bench \
  --json-out benchmarks/poseidon/poseidon_cuda_latest.json \
  --markdown-out benchmarks/poseidon/poseidon_cuda_latest.md \
  --allow-overwrite
```

The command seeds deterministic inputs for Poseidon2 and Poseidon6, records CUDA health
(feature flag, availability, last error) plus Metal runtime status, checks parity against
the scalar path, and emits ops/sec plus speedups into JSON + Markdown under `benchmarks/poseidon/`. CUDA-free hosts
still write the scalar baseline and note the missing accelerator, making the artefact usable
in CI and on CPU-only machines.

## Historical summaries

The checked-in 2025 microbench summaries and manifest predate the current
metadata requirements. Their original export and aggregation scripts are
absent from this checkout. Keep those captures separate from release evidence.

## Generating CSV summaries

Downstream dashboards expect CSV exports that mirror each JSON summary. Run:

```bash
python3 scripts/benchmarks/export_csv.py
```

to produce `poseidon_microbench_*.csv` files (default + scalar rows with shared metadata) alongside
the JSON captures. The helper also converts the Merkle sweep JSON artefacts under
`benchmarks/merkle_threshold/` so CPU-only baselines share the same format.
