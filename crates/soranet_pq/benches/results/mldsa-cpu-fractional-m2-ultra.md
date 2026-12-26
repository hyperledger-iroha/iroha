# Splitting one extra ML-DSA signature across a small CPU batch

Neither partition was faster than equally parallel individual verification
on this loaded M2 Ultra. In the ordinary pool the row partition took
1.6–6.1% longer across 18 settings and the column partition took 6.2–9.5%
longer. Both remain test-only. The public verifier and batch scheduler
have no new dispatch rule.

The useful concurrency probe was usually close to one core despite
the two to four workers available to every method. These results cover
this scheduling environment. They leave dedicated multicore latency open.

## Why split the extra signature?

For `w + 1` checks of equal cost on `w` workers, a schedule of whole checks
has a two-check critical path. Perfect division would cost `1 + 1/w` checks.
The corresponding ideal speedups over indivisible jobs are 1.33×, 1.50×
and 1.60× at two, three and four workers. This is a favorable test for
partitioning. It gives no such advantage at one key per worker.

In the NTT domain each key contributes its own block
`[Âᵢ | −NTT(2ᵈ t₁ᵢ)] [ẑᵢ ; ĉᵢ]`. The batch matrix is block diagonal. The
[experiment](../../src/mldsa_fractional.rs) gives worker `j` one complete
block and part of the final block. The two ways to partition the latter
have different dependencies.

- **Rows** share the transformed challenge and response. A worker expands
  complete rows, transforms the result back, applies the hints and writes
  its part of the ordered transcript. One worker also computes the message
  representative. The caller finishes the commitment hash after the join.
- **Columns** split the response and sum `Â[:, S] ẑ[S]` for disjoint sets
  `S`. Each worker checks its own response norm and starts its transforms
  independently. One worker subtracts the public-key term exactly once.
  Each partial product is reduced in the same Montgomery scale. The caller
  adds the partials modulo `q` before the inverse NTT and hints. Workers
  write 4, 6 or 8 KiB of partial products each, depending on the suite.

The [column sampler and merge](../../src/mldsa_fractional_matrix.rs)
use two properties of these parameters. A column has 4, 6 or 8 independent
entries. Processing pairs alongside the remaining key and short-message
hash covers exactly 10, 15 or 20 hash blocks at five squeezes per entry.
The sum of four partial products is bounded by `4 × 7,374,362` per
frequency, using the verifier's full product bound. For sum `x`,
`k = (x + 2²²) >> 23` has magnitude at most four. As `q = 2²³ − 8191`,
`x − kq` has magnitude at most `2²² + 4 × 8191`, within the inverse NTT
bound. The reduction preserves the residue exactly.

Both variants still expand each key's matrix and reconstruct and compare
its own commitment as in [FIPS 204, Algorithm 8](https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.204.pdf#page=37).
There is no random combination or shared acceptance check. Tests cover
substituted signatures at every position, malformed responses and hints,
error order, the one-key controls and modular addition at the bounds.

## Elapsed time for 32-byte messages

Times are median microseconds per complete batch. Tree runs optimized
`verify_mldsa` calls in a binary tree of joins. Existing uses
`verify_mldsa_batch_split` on the complete slice. The last two columns
give paired speedups against the best of nine individual schedules,
so values below one favor individual checks. The [CSV](mldsa-cpu-fractional-m2-ultra.csv)
also includes mixed lengths, polling workers, every control, variation
across runs and separate CPU measurements.

| ML-DSA | Keys | Workers | Tree µs | Existing µs | Rows µs | Columns µs | Rows speedup | Columns speedup |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 44 | 3 | 2 | 29.90 | 29.89 | 31.45 | 32.34 | 0.9504× | 0.9233× |
| 44 | 4 | 3 | 39.88 | 39.71 | 41.71 | 43.02 | 0.9536× | 0.9255× |
| 44 | 5 | 4 | 50.12 | 50.43 | 52.27 | 54.03 | 0.9573× | 0.9266× |
| 65 | 3 | 2 | 48.76 | 48.81 | 49.34 | 51.89 | 0.9836× | 0.9349× |
| 65 | 4 | 3 | 64.85 | 65.27 | 67.08 | 69.15 | 0.9693× | 0.9393× |
| 65 | 5 | 4 | 81.73 | 82.32 | 84.73 | 86.47 | 0.9608× | 0.9414× |
| 87 | 3 | 2 | 75.56 | 77.10 | 80.15 | 82.98 | 0.9435× | 0.9130× |
| 87 | 4 | 3 | 101.39 | 103.47 | 105.56 | 110.06 | 0.9583× | 0.9205× |
| 87 | 5 | 4 | 127.21 | 130.51 | 133.73 | 137.76 | 0.9591× | 0.9282× |

## Work and scheduling

In a separate serial replay the row partition used 1.7–5.6% more thread
CPU time, the column partition 6.1–10.5% more. The replay models a
critical path as shared setup plus the slowest worker plus the final
merge and hash. It omits dispatch, joins, inter-core transfers and
contention. For whole checks the optimal modeled path is the greater of
the longest check and the sum of the shortest two.

Against whole jobs alone the modeled ratios were 1.149–1.357× for rows
and 1.063–1.285× for columns. An individual schedule can first check
`w` signatures together, then use the same partition on the last one.
Against this control the modeled ratios were 0.981–1.010× and
0.980–1.004× respectively. Both schedules do nearly the same work on
the longest path when the whole checks cost about the same. These
ratios describe the model only.

After each mirrored trial a separate probe ran `w` individual checks.
The sum of CPU time inside those checks divided by the probe's elapsed
time estimates useful concurrency. Only 57 of 7,776 ordinary probes
reached 1.5 cores. The probe cannot identify which workers executed a
particular timed batch.

In the polling stress test workers met at a barrier and looked for work
throughout each trial. Of 2,160 probes, 235 reached 1.5 cores. Elapsed
time was highly variable, with some calls delayed for milliseconds.
Neither partition won the median comparison in any of the 18 settings.
The stress measurements are reported separately in the CSV.

## Reproduction and controls

The CPU run used Apple M2 Ultra, macOS 27.2.1 and Rust 1.99.1 at
optimization level 3. The source snapshot included the workspace's
five-state short-message ML-DSA-87 individual kernel. All methods
shared one executable and one warmed Rayon pool per setting. The timed
snapshot exposed the test driver in a non-test build to exclude the
unit tests' Keccak counters. The following commands exercise the same
driver in the repository's release test binary with counters enabled.

```sh
cargo test --release --locked -p soranet_pq --features rayon --lib fractional::
cargo test --release --locked -p soranet_pq --features rayon --lib fractional:: \
  -- --ignored --nocapture --test-threads=1 > trials.log
```

- Signatures use distinct encoded keys with distinct matrix seeds, empty
  contexts and either 32 bytes or lengths cycling through 0, 1, 31, 32,
  48, 64 and 69 bytes. Each run rotates through 67 inputs per suite and
  length pattern. No prepared keys, cached results or GPUs participate.
  Signing and pool creation precede timing. All verification and joining
  costs are included.
- Nine individual controls use a tree, one or two whole checks per
  queue ticket, a tree with two checks on its first worker, a split of
  each individual check, a split of the final check with the existing
  helper, the new rows or the new columns, and a queue with the new row
  split on the final check. The other methods are the existing batch
  helper and the two batch partitions.
- Each method runs twice in mirrored order. A rotating order balances
  positions over 12 trials. There are 12 warmups per setting and run.
  Ordinary pools use nine runs of 48 measured trials, polling pools
  five runs of 24. Timing fields sum both calls in nanoseconds.
- Durations are medians of run medians. For each run take the median of
  the within-trial control time divided by candidate time for each control.
  Use the smallest of these ratios, then report the median across runs.
  Choosing the fastest control per run favors controls under noise.
  A win means the paired ratio exceeded one. Ratios can differ from
  quotients of displayed medians.
