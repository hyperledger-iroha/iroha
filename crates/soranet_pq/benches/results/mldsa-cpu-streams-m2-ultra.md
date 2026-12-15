# ML-DSA verification with independent keys on Apple silicon

The new arithmetic reduced thread CPU time for individual ML-DSA-44 and
ML-DSA-65 checks by 6.33% and 6.78% on this M2 Ultra. Giving the same
arithmetic to the individual controls left little additional benefit from
batching. Across 120 settings the opt-in batch helper ranged from 0.9784×
to 1.0114× the speed of the strongest individual control. The default
Iroha batch scheduler is unchanged.

**The machine was heavily loaded.** The methods had identical worker
budgets. The typical two-key trial used about one core. In a separate
[stress test](#did-the-workers-actually-run-together) with workers
actively looking for jobs, individual verification won in all six
settings. Dedicated multicore performance remains unmeasured.

## Two distinct keys on a four-worker pool

Times are median elapsed microseconds for both signatures together.
The tree column uses a binary join of optimized individual checks.
The default column uses `pqc_verify_batch_deterministic`. The batch column
uses `verify_mldsa_batch_split`. Speedup compares that helper to the
strongest of four individual controls in each run. A win means the paired
speedup exceeded one.

| ML-DSA | Bytes | Tree µs | Default µs | Batch µs | Speedup | Wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 44 | 32 | 19.93 | 20.06 | 19.69 | 1.0096× | 15/15 |
| 44 | mixed | 19.84 | 19.92 | 19.61 | 1.0107× | 14/15 |
| 65 | 32 | 32.28 | 32.40 | 32.22 | 1.0010× | 12/15 |
| 65 | mixed | 32.39 | 32.48 | 32.31 | 1.0016× | 14/15 |
| 87 | 32 | 54.12 | 54.26 | 54.24 | 0.9977× | 0/15 |
| 87 | mixed | 54.10 | 54.22 | 54.19 | 0.9985× | 1/15 |

The [complete results](mldsa-cpu-streams-m2-ultra.csv) include mixed
lengths, all controls and the observed range across runs. These are
selected 32-byte cases with equal or spare workers.

| Keys | Workers | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| ---: | ---: | ---: | ---: | ---: |
| 2 | 2 | 1.0102× | 1.0019× | 0.9986× |
| 3 | 3 | 1.0036× | 0.9985× | 0.9964× |
| 3 | 6 | 1.0042× | 0.9983× | 0.9955× |
| 4 | 4 | 1.0098× | 1.0008× | 0.9969× |
| 4 | 8 | 1.0106× | 1.0008× | 0.9962× |
| 8 | 8 | 1.0088× | 0.9917× | 0.9788× |

## Which work changed

The [short-message schedule](../../README.md) fills two vector lanes with
matrix streams and an integer lane with the dependent hash chain. For
ML-DSA-44 and ML-DSA-65 the pending public-key and message hash takes
exactly five blocks for each of the first `K/2` matrix pairs. The last
three matrix entries advance alongside the ready commitment prefix.
ML-DSA-44 also extracts the 88-bin hint codes in the final fixed-point
inverse butterflies. All individual controls can use these improvements.

When one worker handles both halves of a join, it retains the complete
state of each sponge and the last padded blocks. Two SHAKE256 streams
can then finish in the same vector instructions. ML-DSA-44 has three
such blocks per key. ML-DSA-65 and ML-DSA-87 have two each on this CPU.
When a second worker picks up a signature, each worker can finish locally.
Only one-item calls split the matrix into row groups. Each key still needs
its own matrix, hash chain, canonical decoding and commitment comparison.

The counter tests explain the size of this opportunity. With five
squeezes per matrix entry, one challenge squeeze and both leaves on
one worker, only the final blocks change width. These counts are for
the two-signature helper on Apple silicon. The different widths have
different costs, so call savings cannot be read as time savings.

| ML-DSA | Per signer, triples + pairs + singles | Two individuals | With paired suffix | Calls saved |
| --- | ---: | ---: | ---: | ---: |
| 44 | 30 + 3 + 3 | 72 | 69 | 3 |
| 65 | 54 + 5 + 2 | 122 | 120 | 2 |
| 87 | 103 + 0 + 2 | 210 | 208 | 2 |

A separate single-thread test compared snapshots before and after the
changes in one executable with 32-byte messages. Each entry is the median
thread CPU time per signature over 192 mirrored trials. Savings are the
median of the per-trial fractional reductions. The direct pair column
uses `verify_mldsa_pair` on one thread.

| ML-DSA | Earlier individual µs | Updated individual µs | CPU saved | Updated direct pair µs per signature |
| --- | ---: | ---: | ---: | ---: |
| 44 | 10.889 | 10.184 | 6.33% | 10.094 |
| 65 | 17.815 | 16.652 | 6.78% | 16.378 |
| 87 | 27.737 | 27.674 | 0.19% | 27.705 |

The snapshots also differ in a separate ML-DSA-87 last-row optimization.
Treat the small change for that suite as inconclusive. The single-thread
comparison used Rust 1.99.1 with optimization level 3 and the same
dependencies for both snapshots. Three executions reused 67 encoded keys.
Each trial timed two mirrored groups of 18 pairs per method after four
warmup trials. This diagnostic isolates CPU work from descheduling.

## Reproduce the parallel comparison

Run the [benchmark](../../../iroha_crypto/benches/mldsa_cpu.rs) on Apple
silicon with default features. The recorded build used Rust 1.99.1,
macOS 27.2.1 and the optimized Cargo bench profile. No GPU work was enabled.

```sh
for i in 1 2 3; do
    cargo bench --locked -p iroha_crypto --bench mldsa_cpu > "data$i.csv"
done
```

- Each invocation covers three suites, 2, 3, 4 and 8 keys, and pools of
  2, 3, 4, 6 and 8 workers. Messages have 32 bytes or a mix of 0, 1,
  31, 32, 48, 64 and 69 bytes. Contexts are empty. Five deterministic
  corpora per suite and shape each rotate through 67 valid signatures
  with distinct matrix seeds. Repeated invocations reuse the corpora.
- The timer includes decoding, key and message hashing, matrix expansion,
  transforms, scheduling, joining and final comparisons. Pool installation,
  key generation and signing precede the timer. No keys are prepared.
- All six methods share the same installed pool. The individual controls
  are `tree`, queues of `one` or `two` checks per ticket, and `split` which
  calls the batch helper on a single item at every tree leaf. The two
  batch methods receive the complete input slice.
- Each of 15 runs per setting has six warmups and 42 mirrored trials.
  Each method occupies every position equally. Each timing field sums
  two calls in nanoseconds. Divide by 2,000 for microseconds per batch.
  The report gives medians of run medians over 75,600 trials in total.
- For each control take the median of its time divided by the helper time
  within each run. Use the minimum of the first three for `vs_best_whole`
  and all four for `vs_best_all`, then take the median across runs.
  `vs_default` compares the helper with the default API.
  `default_vs_best_all` compares the default API with the four controls.
  Selecting the fastest control per run favors the controls when timing
  is noisy. Paired ratios can differ from quotients of the displayed times.

## Did the workers actually run together?

Across the three invocations, process CPU time divided by elapsed time
was 0.44–0.68 including setup. A separate run timed only the six mirrored
methods on two keys and 32-byte messages. The median process CPU to wall
ratio was 1.001–1.002 across suites and two- and four-worker pools.
Process CPU time includes scheduling work.

A second diagnostic woke all workers at a barrier before each trial and
kept them looking for Rayon jobs during it. All workers used the same
macOS user-initiated quality of service. No library thread settings changed.
After each timed trial, a separate pair of individual checks recorded
whether the two verification intervals overlapped on different workers.
The probe measures scheduling opportunities. Overlapping intervals can
include time off CPU.

The earlier helper offered additional row jobs once two workers had
different signers. This performed poorly under contention, particularly
with three row groups per ML-DSA-65 signature. The revised helper keeps
one level of parallelism for multiple keys. The table gives paired ratios
against each version's own individual controls. The probe column refers
to the revised helper's run.

| ML-DSA | Workers | Earlier nested jobs | Revised helper | Probe overlap |
| --- | ---: | ---: | ---: | ---: |
| 44 | 2 | 0.9694× | 0.9899× | 94.05% |
| 44 | 4 | 0.7149× | 0.9324× | 99.52% |
| 65 | 2 | 0.9426× | 0.9916× | 96.9% |
| 65 | 4 | 0.2448× | 0.9802× | 99.64% |
| 87 | 2 | 0.9910× | 0.9939× | 97.38% |
| 87 | 4 | 0.9101× | 0.8934× | 99.64% |

Each diagnostic used ten runs of 84 mirrored trials per setting.
The two versions ran at different times under different loads. Compare
each column with parity. The primary comparison excludes all diagnostics.
