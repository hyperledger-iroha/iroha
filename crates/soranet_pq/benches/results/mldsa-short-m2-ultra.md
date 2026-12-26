# Short-message ML-DSA verification with distinct encoded keys

Apple M2 Ultra, macOS arm64, Rust 1.99.1, release profile. All positions
in a batch have different encoded keys. Each pass includes decoding,
matrix expansion, hashing, polynomial arithmetic and checking every
commitment. No cross-call key preparation. Signing and key generation
precede timing. Each measured batch contains valid signatures.

The large-batch gain comes from distributing the separate matrix
expansions and number-theoretic transforms across the GPU. CPU batching
alone did not consistently beat the individual controls. Small inputs
stay on CPU, and several of those measurements favored individual checks.

## Arithmetic

For each signer the verification row is the inverse NTT of
`sum(A_hat[j] * z_hat[j]) - c_hat * t1_hat`, with the factor of 8,192
already applied to t1. Each 128-thread group works on 256 frequencies.
The two products use the same Montgomery scale, so one signed 64-bit
accumulation and reduction per frequency suffices. The final inverse
butterfly folds the difference twiddle into the inverse scale. A signed
high multiply and a parity change apply the hint without division by
the rounding interval. No two signers share an equation or commitment.

The matrix entries usually require 80, 150 and 280 SHAKE128 permutations
per key across the three suites. Each entry has its own GPU thread.
Bounded rejection sampling signals a CPU retry if it needs more output.
The host accepts a window only if all statuses and all commitment bytes
match. Tests exercise the kernel directly so retries cannot mask a
mismatch on a valid input.

## Hardware and controls

The CPU-only batch and two individual controls use up to eight participants.
Both controls call the optimized `soranet_pq::verify_mldsa` with an empty
context and the full input available. One takes one signature per atomic
ticket, the other takes two. They have no window barrier. Metal uses a
single host submission thread and the M2 Ultra GPU. This adds device
parallelism. The CPU-only result isolates the effect of CPU batching.

The main runs use synchronous macOS dispatch. The secondary control uses
the same eight-thread Rayon pool for both individual schedules and the
public batch call. The host was shared, with other builds in progress.
Scheduler delays, GPU utilization and frequency varied. These timings describe
this shared host. Results on idle hardware may differ.

## 1,024 signatures on 32-byte messages

Times are milliseconds per batch. The speedup compares the Metal
batch with the faster of the two individual schedules within each run.

| Scheduler | Suite | Individual (1) | Individual (2) | Metal | Speedup | Range across runs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Dispatch | ML-DSA-44 | 5.88 | 5.68 | 3.58 | 1.30× | 0.97–1.87× |
| Dispatch | ML-DSA-65 | 9.59 | 10.23 | 4.23 | 1.92× | 1.53–2.17× |
| Dispatch | ML-DSA-87 | 14.68 | 14.77 | 5.83 | 2.17× | 1.14–2.72× |
| Rayon | ML-DSA-44 | 7.26 | 10.43 | 2.02 | 3.58× | 2.37–4.80× |
| Rayon | ML-DSA-65 | 7.77 | 9.75 | 2.48 | 3.20× | 2.70–3.89× |
| Rayon | ML-DSA-87 | 14.58 | 13.81 | 2.80 | 4.71× | 3.16–4.78× |

The GPU has the same six dispatches in both scenarios. The host
scheduler only changes how the call is entered. The timing differences
between the two experiments include variation in system load.

The first eligible 1,024-key call in a fresh process took 84 ms for
ML-DSA-44, 104 ms for ML-DSA-65 and 110 ms for ML-DSA-87. These are
individual observations including initialization. The OS may already
cache compiled code. The timing tables use warmed pipelines and include
copies, command submission, completion and host comparisons on every pass.

## Repeat after the local validation builds

To check the effect of compilation on the measurements, five fresh runs
alternated the order of the two schedulers after the validation builds.
The machine was still shared. Each run used 1,024 distinct signed 32-byte
messages, three warm-up trials and 12 measured trials. The control
implementations and timing method stayed the same. Times are milliseconds
per batch. The CPU-only batch was omitted in this repeat.

| Scheduler | Suite | Individual (1) | Individual (2) | Metal | Speedup | Range across runs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Dispatch | ML-DSA-44 | 3.54 | 3.38 | 1.98 | 1.74× | 1.55–1.87× |
| Dispatch | ML-DSA-65 | 5.83 | 5.43 | 2.37 | 2.31× | 2.14–2.47× |
| Dispatch | ML-DSA-87 | 8.94 | 8.47 | 2.87 | 3.07× | 2.80–3.77× |
| Rayon | ML-DSA-44 | 4.04 | 3.88 | 1.89 | 1.96× | 1.68–2.22× |
| Rayon | ML-DSA-65 | 5.11 | 5.41 | 2.29 | 2.36× | 2.04–2.51× |
| Rayon | ML-DSA-87 | 7.90 | 7.40 | 2.66 | 2.82× | 2.79–2.85× |

## Sizes and message lengths

Ratios above 1 favor batching. The dispatch runs use the Metal-enabled
build. It uses the CPU below 1,024 keys for ML-DSA-44, 768 for ML-DSA-65
and 512 for ML-DSA-87. The 2,048-key case needs two submissions.

| Keys | Bytes | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| ---: | --- | ---: | ---: | ---: |
| 3 | 32 | 0.93× | 0.99× | 0.98× |
| 64 | 32 | 0.99× | 0.93× | 0.91× |
| 128 | 32 | 0.87× | 1.02× | 1.03× |
| 512 | 32 | 0.88× | 0.84× | 2.62× |
| 768 | 32 | 1.10× | 2.16× | 2.37× |
| 1,024 | 32 | 1.30× | 1.92× | 2.17× |
| 2,048 | 32 | 1.14× | 1.56× | 1.95× |
| 1,024 | 0 | 1.64× | 2.31× | 2.45× |
| 1,024 | 69 | 1.68× | 2.55× | 2.79× |
| 1,024 | mix | 2.20× | 2.26× | 1.68× |

The mixed case cycles through 0, 1, 31, 32, 48, 64 and 69 bytes.
All these inputs fit a single padded SHAKE256 block after the 64-byte
key digest and two domain bytes. Longer messages stay on the CPU.

## CPU comparison

The default build runs the same scheduler without Metal. These dispatch
ratios use the same two parallel individual controls and signed inputs.

| Keys | Bytes | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| ---: | --- | ---: | ---: | ---: |
| 3 | 32 | 0.99× | 0.97× | 0.99× |
| 64 | 32 | 0.86× | 0.99× | 0.81× |
| 128 | 32 | 0.96× | 1.09× | 0.77× |
| 512 | 32 | 0.76× | 0.82× | 0.86× |
| 768 | 32 | 0.94× | 0.77× | 0.90× |
| 1,024 | 32 | 0.81× | 0.98× | 0.98× |
| 2,048 | 32 | 0.78× | 0.75× | 0.63× |

On one worker the individual-to-batch CPU time ratios at 64 keys were
1.038×, 1.025× and 1.018× for the three suites respectively. The single
verifier already overlaps independent Keccak permutations. Each new
public seed still requires a separate matrix.

The measured CPU time per individual verification on a single worker
was 10.8, 17.8 and 30.4 microseconds respectively. Dividing the CPU time
for 1,024 such checks by eight gives 1.38, 2.28 and 3.89 ms under ideal
scaling. Those projections exclude scheduler delays and contention.
Actual wall times in these runs were higher. The observed speedups may
shrink or disappear on a quieter host.

## Method

Each scenario rotates the starting signer and timing order. A trial runs
each method twice in mirrored order. The time columns are medians of
run medians, using half the summed elapsed time of the two passes. For
each control, take the median of the paired time ratios within a run.
Use the smaller of the two speedups for that run, then the median over
runs. This need not equal the quotient of two displayed time columns.
The [summary CSV](mldsa-short-m2-ultra.csv) includes both ratios and the
range across runs.

Each main case has five runs, each additional length and fixed-pool case
has three. Each run has two warm-up trials and eight measured trials.
A separate one-worker test uses 75 mirrored trials and per-thread CPU time.
It covers 3 and 64 distinct keys with 32-byte messages.

Run the repository benchmarks for both feature sets with the same CPU
load. The Criterion groups time each method separately.

```sh
cargo bench --locked -p iroha_crypto --bench signature_verification -- batch
cargo bench --locked -p iroha_crypto --features mldsa-metal --bench signature_verification -- batch
```
