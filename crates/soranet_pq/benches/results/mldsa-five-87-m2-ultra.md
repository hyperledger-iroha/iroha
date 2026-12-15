# Five-state Keccak for one-shot ML-DSA-87 on Apple M2 Ultra

**The verifier still misses 30 µs under heavy contention.** In the background
run, the ordinary median fell from 73.833 to 64.209 µs. The fastest calls
with zero and one helper took 62.792 and 37.833 µs respectively. At default
priority the ordinary median for 32-byte messages fell from 27.667 to
25.583 µs. The fraction under 30 µs rose from 83.14% to 86.99%.

## Kernel measurements

The previous short-message path grouped three independent states. The new
kernel runs two vector rounds per scalar round, switching vector pairs at
the halfway point. With five squeezes per matrix entry and one challenge
squeeze, the ordinary check needs 311 useful state permutations. Under
whole-row packing, two sequential commitment blocks remain after the final
row. Grouping the preceding work takes `ceil(309 / 5) = 62` calls. One
output is unused. The 64-call minimum counts invocations under these
assumptions. It sets no deadline on any CPU.

The separate probe timed chains of the actual kernels on one thread.
Each row gives medians in microseconds for samples with identical CPU
numbers before and after. Four chain lengths rotated across 1,024 seeds.
The first comparison holds total work constant. The second times the wide
calls in each verifier, excluding the two final singles, sampling, transforms
and packing. The probe had no added competitors and ran on the shared host.

| Policy and CPU | Previous chain | Current chain | Previous µs | Current µs | Time saved |
|---|---:|---:|---:|---:|---:|
| Background, efficiency | 100 × 3 | 60 × 5 | 51.709 | 42.209 | 18.4% |
| Background, efficiency | 103 × 3 | 62 × 5 | 53.250 | 43.625 | 18.1% |
| Default, performance | 103 × 3 | 62 × 5 | 20.250 | 18.250 | 9.9% |

The 62-call chain alone exceeded the target on efficiency cores. In separate
equal-work trials, the best seven-state and eight-state variants took 46.792
and 49.166 µs on efficiency cores. Their respective five-state controls took
44.166 µs for 315 permutations and 44.833 µs for 320.

## Background priority, 32-byte messages

Each version checked the same 4,096 fresh keys per limit. All caller CPU
readings were on efficiency clusters. Each limit had 16 matched blocks of
256 keys. The new median was lower in all 16 at every limit. The table
keeps scheduler delays and gives both tail percentiles in milliseconds.

| Helper limit | Median µs, previous → current | p95 ms, previous → current | p99 ms, previous → current | Below 30 µs, previous → current |
|---:|---:|---:|---:|---:|
| 0 | 73.833 → 64.209 | 39.521 → 46.037 | 1,024.882 → 870.787 | 0 → 0 |
| 1 | 73.792 → 64.584 | 5.657 → 7.049 | 903.820 → 1,515.971 | 0 → 0 |
| 2 | 73.917 → 64.208 | 13.097 → 9.233 | 105.703 → 95.033 | 30 → 91 |
| 4 | 73.958 → 64.291 | 6.573 → 3.691 | 54.993 → 30.733 | 64 → 25 |

The new two-helper path beat the deadline on 2.22% of calls. With four
helpers the share dropped from 1.56% to 0.61%. The one-minute host load
averages sampled at trial boundaries ranged from 72.9 to 143.4 on 24
logical CPUs. Load dropped during the later runs. Compare versions within
each limit. The experiment does not isolate the effect of changing limits.

## Default priority, 32-byte messages

Each version checked 16,384 distinct keys per limit. Times are in microseconds.
A win means the current median was lower in a matched 256-key block.

| Helper limit | Median, previous → current | p95, previous → current | p99, previous → current | Below 30 µs, previous → current | Wins / 64 |
|---:|---:|---:|---:|---:|---:|
| 0 | 27.667 → 25.583 | 74.500 → 64.167 | 185.458 → 889.750 | 83.14% → 86.99% | 62 |
| 1 | 32.833 → 30.834 | 94.375 → 99.334 | 3,654.584 → 2,687.000 | 40.44% → 43.31% | 33 |
| 2 | 29.208 → 27.917 | 73.958 → 72.042 | 400.750 → 341.167 | 61.57% → 65.55% | 37 |
| 4 | 26.875 → 25.583 | 131.417 → 179.875 | 561.833 → 700.625 | 71.72% → 76.04% | 36 |

For the current ordinary verifier, 98.53% of the 14,464 calls with both CPU
readings on performance cores beat 30 µs. None of the 1,778 with both on
efficiency cores did. With two helpers, the efficiency subset median fell
from 32.375 to 30.416 µs. With four it rose from 27.833 to 28.250 µs.
These subsets can differ in key membership. The `matched_E` and `matched_P`
rows restrict both versions to keys for which all four CPU readings were
on the indicated type. For 3,505 matched efficiency-core keys with two
helpers the median fell from 31.916 to 30.500 µs, while the share under
30 µs slipped from 40.00% to 39.54%. With zero or one helper neither
version beat the deadline on any matched efficiency-core key.

## Scope and reproduction

The [summary CSV](mldsa-five-87-m2-ultra.csv) includes the two studies.
`default` covers 32,768 fresh keys with messages of 0, 1, 32, 64 and 69 bytes
and sampled host load of 115.7–131.6. `loaded` repeats one 4,096-key group
at default and background priority. All contexts were empty. Four competing
integer workloads ran under the same policy as each verifier. On macOS
`taskpolicy -b` lowers the priority of the entire process. Endpoint readings
cannot establish uninterrupted residency or locate the helpers. The `all`
rows include calls that migrated between clusters.

The tests compared the three-state schedule at `e3124751e2` and the
five-state schedule using Rust 1.99.1 with `-O`, default PQC and SIMD
features and the same locked dependencies. They alternated which version
ran first on successive blocks. Zero uses `verify_mldsa`. Other limits
cap available threads. A helper may miss a request. Each pool lives for
one block and is dropped before the next version runs.

Every wall-clock sample includes the encoded key, signature checks, matrix
expansion, arithmetic, hashing, any scheduling delays, local recomputation
and the final comparison. Key generation, signing, input loading and pool
setup and teardown are separate. No key preparation or result cache is used.
Percentiles use nearest rank. The deadline is strictly below 30,000 ns.
Both versions matched RustCrypto on 32,768 valid and 32,768 altered
inputs through ordinary verification and with each helper limit from
one to four. The integrated benchmark runs separately with
`cargo bench --locked -p soranet_pq --bench mldsa_verify`.
