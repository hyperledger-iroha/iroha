# CPU row projection for ML-DSA with distinct keys

The opt-in row projection did not produce a reliable speedup over equally
parallel optimized individual checks on a shared Apple M2 Ultra. For two
32-byte messages and four workers the paired ratios across the three
parameter sets were 0.9971–0.9979×. Across the 72 settings no median
exceeded one against the best individual control. The default batch
schedule remains unchanged.

## Two keys and four workers

Times are elapsed microseconds per **two signatures**. Ratios above one
favor the opt-in batch helper. The whole-signature column uses the best of
three individual schedules. The last comparison also gives individual
checks the same matrix row projection as the batch. Wins use this stronger
comparison.

| Suite | Bytes | Batch µs | vs whole signatures | vs split individuals | vs best of all | Wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 44 | 32 | 21.82 | 0.9973× | 1.0475× | 0.9971× | 2/30 |
| 44 | mixed | 23.36 | 0.9976× | 1.0493× | 0.9973× | 5/30 |
| 65 | 32 | 35.14 | 0.9979× | 1.0214× | 0.9979× | 4/30 |
| 65 | mixed | 42.81 | 0.9976× | 1.0210× | 0.9976× | 3/30 |
| 87 | 32 | 69.57 | 0.9982× | 1.0473× | 0.9976× | 5/30 |
| 87 | mixed | 57.53 | 0.9984× | 1.0470× | 0.9982× | 6/30 |

The shared machine was heavily loaded. Pool sizes limit concurrency but do
not reserve cores. These measurements cover 86,400 mirrored trials and
measure elapsed time under contention. Small differences around one should
be interpreted as a tie. The table below gives the range across the three
suites against the strongest individual control.

| Keys | Workers | 32 bytes | Mixed short messages |
| ---: | ---: | ---: | ---: |
| 2 | 4 | 0.9971–0.9979× | 0.9973–0.9982× |
| 3 | 6 | 0.9947–0.9959× | 0.9947–0.9970× |
| 4 | 8 | 0.9920–0.9960× | 0.9910–0.9970× |
| 4 | 4 | 0.9927–0.9954× | 0.9961–0.9974× |
| 8 | 8 | 0.8793–0.9809× | 0.8920–0.9893× |

## What changes in the equation

For each key, write the matrix product in the number-theoretic transform
(NTT) domain as
`B x = [Â | −NTT(2ᵈ t₁)] [ẑ, ĉ]ᵀ`. For any row selection `P`,
`P · INTT(B x) = INTT((P B) x)` because the inverse transform acts
independently on each polynomial. Each worker also takes the corresponding
hint rows and writes its own slice of the packed output. The caller hashes
those slices in order with that signer's message digest. The final hash stays sequential within each signature.
Every key still requires its own matrix expansion and commitment comparison
as in [FIPS 204, Algorithm 8](https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.204.pdf).

The workers share the response and challenge transforms for one signature.
Adjacent row pairs preserve the odd-column sampler. ML-DSA-44 uses 2+2 rows,
ML-DSA-65 uses 2+2+2 and ML-DSA-87 uses 4+4. The first group overlaps
the key and message hash with matrix sampling. An alternative column partition
required merging 8–16 KiB of partial sums per worker before inverse
transforms. The retained row partition writes only packed output.

In an exploratory comparison with two 32-byte messages on four workers,
row partitioning was 1.665×, 1.283× and 1.334× as fast as column partitioning
for ML-DSA-44, -65 and -87. Those are medians of 15 runs with 42 mirrored
trials each in a test build. These numbers compare prototypes only.

## Why the helper is opt-in

`verify_mldsa_batch_split` uses the caller's installed multi-worker Rayon
pool on Arm SHA3 with `simd` and messages shorter than 70 bytes. Each job
keeps its full matrix if no other worker has taken a key when its transforms
finish. No extra pool starts. The one-key control can immediately offer its
rows to other workers. The default `pqc_verify_batch_deterministic` schedule
is unchanged.

A separate pilot offered row splitting for two, three and four keys in
pools with twice as many workers. Over 15 runs with 32-byte messages,
the ratios against the strongest of all four controls were 1.022–1.040× for
two keys, 0.959–1.008× for three and 0.959–0.973× for four. Restricting the
candidate to two keys on four workers and repeating for 30 runs gave
0.987×, 0.990× and 0.991× for ML-DSA-44, -65 and -87. We removed this
automatic selection. These earlier measurements are excluded from the
[direct helper results](mldsa-cpu-rows-m2-ultra.csv).

## Reproduction

This report records the five-method benchmark before the short-message
hash schedule changed. The [current comparison](mldsa-cpu-streams-m2-ultra.md)
adds the default batch API and two smaller worker pools.

Run the [benchmark](../../../iroha_crypto/benches/mldsa_cpu.rs) from the
repository root with the default features on an Apple M2 Ultra. The recorded
build used Rust 1.99.1, the optimized Cargo bench profile and no Metal.

```sh
for i in 1 2 3 4 5 6; do
    cargo bench --locked -p iroha_crypto --bench mldsa_cpu > "data$i.csv"
done
```

- Each invocation covers all three suites, 2, 3, 4 and 8 distinct keys,
  4, 6 and 8 workers, and fixed 32-byte or mixed 0, 1, 31, 32, 48, 64 and
  69-byte messages. Each of five deterministic corpora per suite and shape
  contains 67 valid signatures with distinct matrix seeds and empty contexts.
  Inputs rotate within a corpus. Repeated invocations reuse the same seeds.
- The timer covers public verification, including decoding, matrix
  expansion, hashing, transforms, scheduling and joining. Input preparation,
  signing and pool installation precede timing. No prepared keys or cached
  verification results are used.
- All five methods use the same pool. `tree`, `one` and `two` call
  `verify_mldsa` in a binary join tree or a queue of one or two checks
  per job. `split` calls `verify_mldsa_batch_split` on a single item at
  each tree leaf. `batch` calls the same helper once with the full batch.
- Each of 72 settings has 30 runs. Each run has five warmups and 40
  measured trials. Every trial runs each method twice in mirrored order,
  rotating the starting method. Divide each summed nanosecond field by
  2,000 for microseconds per call. The results CSV reports medians of run medians.
- Within a trial divide the individual time by the batch time. Take the
  median for each control within each run. The smallest of the first
  three ratios gives `vs_best_whole` for that run. Including `split` gives
  `vs_best_all`. Report the median of each ratio across runs. The low,
  high and wins columns give the observed extremes and count above one.
  Selecting the fastest control per run favors individual verification
  when timings are noisy. Paired ratios can differ from quotients of the
  displayed time medians.
