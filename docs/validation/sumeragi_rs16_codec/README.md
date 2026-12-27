# Sumeragi compact RS16 recovery on Apple M4 Max

The resource target is one 16 MiB body recovered per second on a 16-core
Apple M4 Max with 128 GiB RAM. For each of the four cases below, the lower
endpoint of Criterion's 95% throughput interval must reach 16 MiB/s and
the standalone benchmark process must stay at or below 512 MiB peak RSS.
These limits were chosen before running the measurement.

The [benchmark](../../../crates/iroha_primitives/benches/rs16.rs) uses four
256 KiB data rows and two parity rows per stripe. It erases data rows 0 and
1 of every stripe and keeps rows 2 through 5. A 1 MiB body has one stripe
and a 16 MiB body has sixteen. Both the native NEON backend and the scalar
fallback reconstruct the same deterministic input. Setup checks the recovered
payload and codeword against the originals. The timed operation reserves
codec backing, reconstructs the payload and codeword, and drops the outputs.
The row predicate accepts all rows. Signature and digest verification, peer
transport, concurrent acquisitions, consensus and State application require
separate daemon measurements.

## Measurements

All four cases passed both limits on 2026-12-03. The machine ran other builds
during the measurements. The one-minute load average at the start of each
process ranged from 286 to 308. The intervals describe Criterion's estimate
of time per operation on that host. Individual requests can take longer.

| Backend | Body | Time per operation, ms (95% interval) | Throughput, MiB/s | Lower 95% throughput, MiB/s | Peak RSS, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| NEON | 1 MiB | 10.59 (9.72–11.69) | 94.41 | 85.53 | 105.47 |
| NEON | 16 MiB | 156.95 (139.25–174.24) | 101.94 | 91.83 | 142.16 |
| Scalar | 1 MiB | 24.58 (21.39–28.34) | 40.68 | 35.29 | 105.45 |
| Scalar | 16 MiB | 385.51 (345.71–425.30) | 41.50 | 37.62 | 139.38 |

The run used macOS 27.2.1, Rust 1.99.1, Criterion 0.8.2 and the Cargo bench
profile at optimization level 3. Cargo compiled the benchmark, the codec
and its allocation crate from the working tree at
`b96fa159fced424a8d989529ddcef5823b8ddd39`. The codec had a local addition
to its unit tests. The library enabled `default`, `json` and `simd-accel`.
The [measurement record](measurement.json) contains the binary and codec source
hashes, host and compiler versions, raw iteration counts, sample times and
confidence intervals. The [process output](output.txt) records measured RSS
in bytes, load and exit status for each case.

The [frozen daemon qualification](../sumeragi_rs16_daemon/frozen_qualification.json)
also records four fresh measurements of this benchmark. Both the scalar and
NEON runs met the throughput and RSS limits at both sizes. The record includes
each process's raw samples, confidence interval, executable digest and peak RSS.

## Reproduction

Build the benchmark in the checkout's warm target using the pinned toolchain.
Cargo prints the executable path when it finishes.

```sh
scripts/cargo_fast.sh --stable-local-metadata --linker off -- bench --locked \
  --target aarch64-apple-darwin -p iroha_primitives --features simd-accel \
  --bench rs16 --no-run
```

Set `RS16_BENCH` to that executable. Run each case in a separate process
so Darwin's `maximum resident set size` measures the benchmark, including
setup and Criterion analysis. The fixture initializes both sizes and both
backends in every process, including processes timing only the 1 MiB case.
Criterion measures twenty samples after a one-second warmup with a four-second
measurement target.

```sh
export CRITERION_HOME="$(mktemp -d)"
for backend in simd scalar; do
  for body in 1MiB 16MiB; do
    /usr/bin/time -l "$RS16_BENCH" --bench --noplot \
      "^rs16_compact_${backend}/reconstruct_funded/${body}$"
  done
done
```
