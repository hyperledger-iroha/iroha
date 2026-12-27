# ML-DSA batch verification across message lengths

Apple M2 Ultra, macOS arm64, Rust 1.99.1. The two release builds used
the default features of `iroha_crypto`. Every signature within a batch
had a different public key and message. Each verification checked its own
challenge with an empty context.

The prior build used the [NEON transform and SHAKE256 block optimizations](mldsa-distinct-batch-m2-ultra.md).
It paired sorted neighbours, started parallel work at eight fresh keys
and ran the whole window serially in input order above 8 MiB. The combined
build includes the two-state message and matrix schedule, matching based on
padded block counts, earlier parallel work and bounded window splitting.

The largest elapsed gain was **3.16–3.45×** for 64 fresh keys alternating
between 32 bytes and 256 KiB. This workload regained parallel work and
pairing across similar lengths. Its one-worker CPU reduction was 34.6–46.5%.
In all nine runs, each suite was faster on this workload than the prior
batch. Per-run speedups varied from 1.55× to 8.14× across suites.

For two inputs of 32 bytes and 64 KiB, both builds used one worker.
The combined schedule saved 8.7–15.7% CPU over the prior batch. For 64
short messages, performance was close to parallel individual checks.

## Small batches of fresh keys

For 32-byte messages the following ratios compare elapsed time against the
prior batch. Larger values favor the combined build. A batch of four fresh
keys can start parallel work. Uniform messages below 70 bytes can use
individual jobs if pairing would leave workers idle.

| Keys | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| ---: | ---: | ---: | ---: |
| 4 | 1.11× | 1.23× | 1.32× |
| 6 | 1.52× | 1.60× | 1.76× |
| 7 | 1.54× | 1.80× | 1.92× |
| 8 | 1.06× | 1.06× | 1.12× |
| 12 | 1.04× | 1.10× | 1.07× |
| 15 | 1.01× | 1.03× | 1.01× |
| 64 | 0.99× | 1.06× | 1.00× |

## Comparisons against optimized individual verification

All four ratios compare elapsed times. **Serial** runs the current optimized
individual verifier in a loop. **Parallel (1)** and **parallel (2)** run
that verifier with one or two signatures per job and the same limit of
eight workers. Both controls can schedule the entire input at once. The
batch keeps at most 128 signatures and 8 MiB in a window. A single larger
message runs alone. The final columns measure CPU time on one worker.
Negative savings indicate that the batch took more CPU time.

Slash-separated sizes alternate in input order. The staggered case uses
32, 4,096, 4,096, 8,192, 8,192, 16,384, 16,384 and 32,768 bytes.
Every encoded-key pass includes full matrix expansion.

| Keys | Bytes | Suite | vs prior batch | vs serial | vs parallel (1) | vs parallel (2) | CPU saved vs prior | CPU saved vs serial |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 32 | ML-DSA-44 | 1.11× | 1.06× | 1.00× | 1.03× | 0.3% | 2.9% |
| 4 | 32 | ML-DSA-65 | 1.23× | 1.18× | 1.00× | 1.11× | -1.7% | -0.2% |
| 4 | 32 | ML-DSA-87 | 1.32× | 1.29× | 0.99× | 1.12× | 0.5% | 1.5% |
| 64 | 32 | ML-DSA-44 | 0.99× | 2.80× | 0.96× | 1.00× | 0.6% | 3.0% |
| 64 | 32 | ML-DSA-65 | 1.06× | 2.96× | 1.00× | 0.99× | -1.1% | -0.2% |
| 64 | 32 | ML-DSA-87 | 1.00× | 2.91× | 0.97× | 0.98× | 1.2% | 1.4% |
| 2 | 32 B / 64 KiB | ML-DSA-44 | 1.10× | 1.09× | 1.15× | 1.17× | 8.7% | 7.9% |
| 2 | 32 B / 64 KiB | ML-DSA-65 | 1.17× | 1.14× | 1.28× | 1.28× | 13.7% | 12.7% |
| 2 | 32 B / 64 KiB | ML-DSA-87 | 1.20× | 1.16× | 1.15× | 1.28× | 15.7% | 14.2% |
| 8 | Staggered | ML-DSA-44 | 1.12× | 1.33× | 1.14× | 1.18× | 11.0% | 14.8% |
| 8 | Staggered | ML-DSA-65 | 1.08× | 1.08× | 1.01× | 1.06× | 6.5% | 4.3% |
| 8 | Staggered | ML-DSA-87 | 1.08× | 1.54× | 1.01× | 1.05× | 3.5% | 1.6% |
| 64 | 64 KiB | ML-DSA-44 | 0.94× | 5.41× | 1.43× | 1.40× | 0.3% | 40.7% |
| 64 | 64 KiB | ML-DSA-65 | 1.01× | 4.43× | 1.15× | 1.25× | -0.1% | 33.4% |
| 64 | 64 KiB | ML-DSA-87 | 0.92× | 3.60× | 0.98× | 1.01× | 3.8% | 24.8% |
| 64 | 32 B / 64 KiB | ML-DSA-44 | 0.97× | 3.81× | 1.33× | 1.49× | 0.6% | 35.6% |
| 64 | 32 B / 64 KiB | ML-DSA-65 | 0.99× | 3.02× | 1.24× | 1.26× | -0.4% | 26.6% |
| 64 | 32 B / 64 KiB | ML-DSA-87 | 1.07× | 4.01× | 1.14× | 1.11× | 0.4% | 16.2% |

## At the 8 MiB boundary

The first workload exactly fills a window. Adding one byte to every
message makes the second workload 64 bytes larger. Alternating short and
long messages puts the third workload 1,024 bytes above the limit. Both
oversized workloads run as 63 signatures followed by a singleton. The
parallel individual controls have no such barrier.

| Keys | Bytes | Suite | vs prior batch | vs serial | vs parallel (1) | vs parallel (2) | CPU saved vs prior | CPU saved vs serial |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 128 KiB | ML-DSA-44 | 0.93× | 5.03× | 1.29× | 1.33× | -0.1% | 46.0% |
| 64 | 128 KiB | ML-DSA-65 | 1.02× | 3.25× | 1.08× | 1.17× | 2.1% | 41.5% |
| 64 | 128 KiB | ML-DSA-87 | 0.99× | 4.23× | 1.09× | 1.15× | 1.0% | 34.1% |
| 64 | 128 KiB + 1 B | ML-DSA-44 | 1.78× | 3.57× | 0.99× | 1.10× | -1.2% | 43.5% |
| 64 | 128 KiB + 1 B | ML-DSA-65 | 2.14× | 3.01× | 1.03× | 1.32× | -2.6% | 39.6% |
| 64 | 128 KiB + 1 B | ML-DSA-87 | 2.02× | 3.17× | 0.88× | 1.06× | -7.4% | 33.5% |
| 64 | 32 B / 256 KiB | ML-DSA-44 | 3.45× | 3.55× | 1.07× | 1.13× | 46.5% | 46.7% |
| 64 | 32 B / 256 KiB | ML-DSA-65 | 3.17× | 3.06× | 0.95× | 1.01× | 40.1% | 39.8% |
| 64 | 32 B / 256 KiB | ML-DSA-87 | 3.16× | 2.87× | 0.77× | 1.09× | 34.6% | 33.3% |

The uniform workload just over the limit gained 1.78–2.14× in elapsed
time while using 1.2–7.4% more CPU than the prior batch. The split leaves
two signatures without partners. For the alternating workload, the
ML-DSA-87 batch took 29.9% longer than parallel individual checks with
one signature per job, despite using 33.3% less CPU on one worker.

## Returning signers

All methods in this table reuse one prepared key per distinct signer.
The times exclude key setup and teardown.

| Keys | Bytes | Suite | vs prior batch | vs serial | vs parallel (1) | vs parallel (2) | CPU saved vs prior | CPU saved vs serial |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 32 | ML-DSA-44 | 1.08× | 1.66× | 1.07× | 1.09× | 2.8% | 16.0% |
| 64 | 32 | ML-DSA-65 | 1.10× | 1.40× | 1.02× | 1.07× | 2.6% | 12.8% |
| 64 | 32 | ML-DSA-87 | 1.05× | 2.16× | 1.02× | 1.06× | 3.9% | 11.3% |
| 64 | 32 B / 256 KiB | ML-DSA-44 | 2.72× | 2.87× | 1.00× | 0.92× | 46.0% | 46.1% |
| 64 | 32 B / 256 KiB | ML-DSA-65 | 3.28× | 3.16× | 1.10× | 1.08× | 45.3% | 45.5% |
| 64 | 32 B / 256 KiB | ML-DSA-87 | 4.13× | 3.14× | 0.94× | 1.10× | 45.7% | 44.7% |

## Measurement procedure

The harness loaded both Rust libraries in one process, alternating load
order between runs. It generated the same corpus from FIPS seeds
`[0x2a + i; 32]` and messages filled with byte `i`. It checked key
uniqueness before timing. All inputs were generated and signed before
the timer started. The public batch entry points included admission checks.
The individual controls used `soranet_pq::verify_mldsa` or
`MlDsaPreparedVerifyingKey::verify`. Every timed call required success.

After three warmup trials per case, the driver rotated the starting method
and repeated the methods in reverse order. Timers ran inside Rust.
For paired trial totals `A` (control) and `B` (batch), speedup is the median
of `A/B`. CPU saved is the median of `100 × (1 − B/A)`. The CPU clock
measured the calling thread in a one-worker Rayon pool. Wall time used
`Instant` outside a pool with synchronous system dispatch.

There were nine elapsed runs and three CPU runs. Short, staggered and
two-signature cases used 41 elapsed trials per run and 23 CPU trials
per run where measured. The remaining cases had 11 elapsed and nine CPU
trials per run. The host was heavily shared. Interpret elapsed timings
as workload observations, especially for long messages.

The [summary CSV](mldsa-window-m2-ultra.csv) gives all per-run ratios.
Absolute times are medians of the two-pass mean per signature. The
ratios above are computed within trials, so dividing two time medians
can give a different answer.

Use `cargo bench -p iroha_crypto --bench signature_verification -- batch`
and the `prepared` filter to benchmark the current build. Those Criterion
cases use their own sampling schedule. The before-and-after results above
use interleaved builds.
