# Fresh-key ML-DSA-87 on Apple M2 Ultra

This earlier comparison used a fixed opening pair and four helpers. See the
[three-state helper-limit measurements](mldsa-limited-87-m2-ultra.md) for the
105-call schedule and results under heavier contention.

**The adaptive verifier improved the fraction of short calls below 30 µs.
It still missed that deadline under load.** With two competing threads,
25,592 of 32,768 calls met it at default priority. At background priority
only 2,270 met it. Keeping a pool alive does not ensure its threads run.

## Matched calls

Each row includes 32,768 distinct encoded public keys. Times are wall-clock
microseconds, with nearest-rank percentiles. The previous verifier assigned
fixed row pairs. The adaptive verifier splits the same 56 matrix entries
according to the number of helpers that start in time.

| Extra threads | Policy | Schedule | Median | p95 | p99 | Below 30 µs |
|---:|---|---|---:|---:|---:|---:|
| 0 | Default | Previous | 26.584 | 84.000 | 234.583 | 65.50% |
| 0 | Default | Adaptive | 24.000 | 56.959 | 204.458 | 81.98% |
| 0 | Background | Previous | 73.500 | 1,082.417 | 7,546.458 | 0.82% |
| 0 | Background | Adaptive | 73.375 | 1,081.791 | 7,449.958 | 4.50% |
| 2 | Default | Previous | 28.416 | 76.292 | 213.291 | 51.67% |
| 2 | Default | Adaptive | 24.125 | 52.208 | 218.042 | 78.10% |
| 2 | Background | Previous | 73.625 | 891.708 | 4,300.917 | 2.17% |
| 2 | Background | Adaptive | 73.333 | 813.834 | 4,290.417 | 6.93% |

With two extra threads the adaptive median was lower in 112 of 128
default-priority blocks and 89 of 128 background blocks. Default p99
increased slightly. In the **32-byte subset** with two extra threads,
each schedule processed 16,384 keys. At default priority the median went
from 27.500 to 24.042 µs and the share below 30 µs from 53.97% to 78.81%.
At background priority the median went from 73.708 to 73.417 µs and the
share below 30 µs from 0.20% to 2.22%.

## CPU placement and contention

The Mac has 16 performance and eight efficiency cores. With two extra
threads at default priority, 21,276 adaptive calls had both caller
endpoints on efficiency CPUs. Of those, 15,656 (73.59%) finished below
30 µs, with median 24.125 and p95 52.833 µs. The previous schedule had
18,091 such calls, 23.16% below 30 µs and median 41.541 µs. The fraction
below 30 µs with both endpoints on performance CPUs slipped from 89.85%
to 88.87%. These subsets have different membership and can include
helpers on either cluster.

Background measurements used `taskpolicy -b` for the entire process.
Every recorded background caller endpoint was on CPUs 0–3 or 12–15.
This policy also lowers priority. Two observations cannot establish
pinning or uninterrupted residence.

In a separate instrumented 16,384-call background run with 32-byte
messages and no added threads, 12,266 calls admitted zero or one helper.
None of those met 30 µs. Among 172 calls where all four helper results
were used and the five threads had distinct unchanged efficiency CPU
endpoints, 160 met the deadline. Median time in that subset was 24.042 µs,
p95 was 30.917 µs and p99 was 36.542 µs. The complete instrumented run
had a 72.875 µs median and 6.13% below 30 µs. Instrumentation changes
timing and was excluded from the matched comparisons.

## Method

The [per-run data](mldsa-fresh-87-m2-ultra.csv) cover eight groups of
4,096 fresh keys with message lengths 32, 32, 32, 32, 0, 1, 64 and 69 bytes
and empty contexts. Each version visits each input once per policy and
workload. Both versions used Rust 1.99.1 with `-O`, the same dependencies
and the default PQC and SIMD features. The versions alternate which runs
first on successive blocks of 256 keys. One pool at a time is live.

The shared host's one-minute load average was 50.9–55.6 in the first
sweep (`raw`) and 48.6–52.9 in the second (`loaded`). Two additional
integer workloads ran at the verifier's priority in the second sweep.
Compare schedules within a sweep. The changing host load prevents
isolating the effect of adding threads across sweeps.

Each call includes decoding, expansion, arithmetic, hashing, scheduling
delays, any local recomputation and the final comparison. Signing, key
generation and pool lifetime are separate. First calls and migrations
remain in the results. In a separate 64-key test, constructing the pool,
verifying once and dropping the pool on every call took 279.916 µs at
the median.

The independent 4,096-key crate benchmark also illustrates why the pool
is opt-in. At default priority with 32-byte messages, ordinary verification
had 3,474 calls below 30 µs and the adaptive pool had 3,121. Their medians
were 27.916 and 28.041 µs, respectively. The pool reduced p95 from 73.208
to 41.875 µs. This benchmark runs the ordinary verifier first, so load
and placement changes between passes can affect the comparison.

## Work distribution

With five squeezes per matrix entry and one per challenge, the 56 matrix
entries need 280 Keccak permutations. The key, message, challenge and
commitment add 20, 1, 1 and 9. The ordinary Apple silicon kernel in this run fit
these 311 permutations into one pair, 102 triples and three singles.
The minimum number of calls from width alone is 104 at width three.
This counting bound does not predict latency.

With three helpers each expands 16 entries and the caller expands eight.
With two helpers each expands 23 entries and the caller expands ten.
These counts assume no repeated work. The caller can schedule the first
eight entries and 20 hash blocks in exactly 20 triples, the width bound
for those 60 permutations. It can also absorb the first six commitment
blocks before the last two rows arrive. Rejections and recomputing
unavailable rows or columns can add work.

## Reproduce the crate benchmark

Run `cargo bench --locked -p soranet_pq --bench mldsa_verify` for the
[4,096-key benchmark](../mldsa_verify.rs). Use `verify_mldsa` for a caller
without a pool. With spare cores, reuse `MlDsa87Verifier::new()?` across
encoded keys and call `verifier.verify(public_key, context, message, signature)?`.
The type is available from `soranet_pq` and `iroha_crypto` with PQC.
The helper path requires Arm SHA3, SIMD and at most 69 context and
message bytes combined. Other calls use ordinary verification.
