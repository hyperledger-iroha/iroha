# One-shot ML-DSA-87 with limited helpers on Apple M2 Ultra

This comparison used the three-state kernel. See the
[five-state measurements](mldsa-five-87-m2-ultra.md) for the subsequent
kernel and fresh-key results.

**Verification still exceeded 30 µs under heavy contention.** At default
priority, ordinary verification had the highest share below 30 µs (88.70%)
over 32,768 keys. Four helpers gave the lowest median (23.959 µs).
At background priority no call beat 30 µs with zero or one helper.

## Background priority, 32-byte messages

Each version checked the same 4,096 distinct encoded public keys once per
helper limit. All caller CPU readings were on efficiency clusters.
The table keeps the long scheduling delays and reports the tail in milliseconds.

| Helper limit | Previous median (µs) | Current median (µs) | Current p95 (ms) | Current p99 (ms) | Previous below 30 µs | Current below 30 µs |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 73.625 | 73.375 | 20.890 | 441.466 | 0 (0.00%) | 0 (0.00%) |
| 1 | 73.792 | 73.667 | 17.774 | 113.187 | 0 (0.00%) | 0 (0.00%) |
| 2 | 73.584 | 73.459 | 16.853 | 321.873 | 53 (1.29%) | 111 (2.71%) |
| 4 | 73.583 | 73.458 | 12.324 | 145.786 | 80 (1.95%) | 71 (1.73%) |

All four p95 values increased. Previous p95 values at limits 0, 1, 2 and 4
were 8.876, 14.627, 12.108 and 8.585 ms. The two-helper schedule beat
30 µs more often, while four helpers reached it less often.

The whole process ran under `taskpolicy -b`, including helpers and competing
threads. This lowers priority. Reading the CPU before and after each call
cannot establish uninterrupted residence or say where a helper ran. These
results describe the shared machine under this policy. Host load and CPU
placement varied across limits.

## Default priority, 32-byte messages

Each version checked 16,384 fresh keys per limit. Times are in microseconds.
A win means the current median was lower on a matched block of 256 keys.

| Helper limit | Previous median | Current median | Current p95 | Current p99 | Previous below 30 µs | Current below 30 µs | Wins / 64 |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 27.750 | 27.500 | 72.917 | 83.667 | 89.99% | 90.74% | 61 |
| 1 | 35.625 | 31.875 | 73.167 | 227.708 | 35.06% | 46.90% | 39 |
| 2 | 29.458 | 28.958 | 44.333 | 218.750 | 54.06% | 69.15% | 43 |
| 4 | 23.959 | 23.875 | 73.416 | 332.167 | 82.34% | 85.91% | 38 |

The one- and four-helper p99 increased from 197.667 and 285.541 µs.
The distribution of caller placements also changed. With two helpers the
number of calls with both CPU readings on efficiency cores fell from 8,173
to 6,250. In that subset the median fell from 32.000 to 30.333 µs and
the share below 30 µs rose from 43.24% to 46.88%. With four helpers that
share fell from 77.63% to 75.09%. These subsets contain different keys.

With ordinary verification, 14,867 of 14,982 calls with both readings on
performance cores beat 30 µs (99.23%). None of 1,360 calls with both readings
on efficiency cores did. With one helper the efficiency subset had a
46.000 µs median and zero hits in 5,240 calls.

## What changed

The ordinary path squeezes one matrix stream alongside the first public-key
and challenge blocks. It saves the full state for row 7, column 5. Regrouping
the last row fills every lane until the last two commitment blocks. For
five squeezes per matrix entry and one challenge block, there are
`56 × 5 + 20 + 1 + 1 + 9 = 311` single-state permutations. Seven complete
rows and the message representative give 960 bytes, enough for seven
136-byte commitment blocks. The last two must run in order after row 7.
The three-lane lower bound with whole rows is
`ceil((311 − 2) / 3) + 2 = 105` calls. All 64 instrumented 32-byte checks
used 103 triples and two singles, down from 106 total calls. Rejection
sampling still refills each stream as needed.

In a separate chained-kernel test, 103 triples alone took a median of
53.209 µs (minimum 53.000) across 1,880 background calls with the same
efficiency CPU at both endpoints. Even 52 triples took 26.917 µs at the
median. Those timings exclude the remaining two single calls, sampling,
transforms, row packing and coordination. The bound counts calls for this
schedule model. It gives no universal minimum wall time.

The cooperative path lets late workers supply complete row pairs when
none arrived during the transforms. With one early helper, the caller
computes rows 4–5 before collecting the helper's columns. Waiting earlier
hurt performance in a preliminary 32,768-key default-priority run. The
one-helper median rose from 34.458 to 40.709 µs and the share below 30 µs
fell from 41.26% to 35.75%. In the final mixed-length run that share rose
from 31.10% to 44.14%. Each comparison uses its own interleaved control.

## Measurement scope

The [summary CSV](mldsa-limited-87-m2-ultra.csv) includes both versions and
caller subsets. `default` covers 32,768 distinct keys with 0, 1, 32, 64 or
69 message bytes. `loaded` repeats one 4,096-key group at both priorities.
Both studies used empty contexts and four competing integer workloads.
One-minute host load ranged from 59.1 to 70.5 in the first study and
66.3 to 80.5 in the second, on 24 logical CPUs. The `all` endpoint
rows include migrations between clusters. `E` and `P` require both readings
on the indicated core type.

Both builds used Rust 1.99.1 with `-O`, default PQC and SIMD features,
and the same dependencies. The comparison held concurrent Rayon work
separate. The earlier schedule received the same constructor limit.
Versions alternated which ran first on successive 256-key blocks.
Only one helper pool was live at a time. The limits describe threads
available, regardless of how many actually contributed. Zero uses
`verify_mldsa` directly.

The timer includes decoding, matrix expansion, arithmetic, hashing,
local recomputation, scheduling delays and the final comparison.
Key generation, signing and pool construction and teardown were separate.
Percentiles use nearest rank. The cutoff is strictly below 30,000 ns.
The ordinary and cooperative paths in both builds matched RustCrypto on
32,768 valid and 32,768 altered inputs. To time the integrated checkout
with all helper limits, run `cargo bench --locked -p soranet_pq --bench mldsa_verify`.
