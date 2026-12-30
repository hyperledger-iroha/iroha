# ML-DSA verification with distinct public keys

All signatures in a batch used different public keys and messages, with an
empty context. The previous build already used paired Arm SHA3, overlapped
key preparation and an eight-worker limit. The new build retains the NEON
transform order across pointwise products, keeps SHAKE256 state in registers
across full message blocks and lowers the parallel threshold for encoded
keys from 16 signatures to eight. Both individual controls use the new
optimized arithmetic.

## Fresh encoded keys

Every timed pass included matrix expansion for every signer. For 32-byte
messages, starting parallel work at four pairs gave the following elapsed
speedups over the previous batch verifier.

| Signatures | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| ---: | ---: | ---: | ---: |
| 8 | 1.29× | 1.53× | 1.98× |
| 12 | 1.77× | 2.16× | 2.30× |
| 15 | 2.29× | 2.52× | 2.56× |

The gain at these sizes came mainly from scheduling. Against individual
checks with the same worker budget, the nine cases ranged from 0.98× to
1.04×. The odd case included verification of the final signature.

At 64 signatures, both builds already used parallel workers. The three
ratios below compare elapsed time, with values above 1 favoring the new
batch. The last two columns compare CPU time on one worker. Alternating
messages switch between 32 and 65,536 bytes in input order.

| Suite | Message bytes | vs previous batch | vs serial individual | vs parallel individual | CPU saved vs previous batch | CPU saved vs individual |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 32 | 0.99× | 2.95× | 1.00× | 1.3% | 3.5% |
| ML-DSA-65 | 32 | 1.03× | 3.21× | 1.00× | 1.3% | 2.4% |
| ML-DSA-87 | 32 | 1.03× | 2.95× | 1.00× | 2.2% | 1.6% |
| ML-DSA-44 | 65,536 | 1.01× | 4.75× | 1.37× | 6.9% | 40.6% |
| ML-DSA-65 | 65,536 | 0.94× | 3.57× | 1.18× | 6.3% | 33.9% |
| ML-DSA-87 | 65,536 | 1.05× | 3.72× | 1.29× | 10.1% | 21.8% |
| ML-DSA-44 | Alternating | 1.09× | 4.77× | 1.48× | 5.9% | 35.7% |
| ML-DSA-65 | Alternating | 1.00× | 4.52× | 1.25× | 5.2% | 28.4% |
| ML-DSA-87 | Alternating | 1.10× | 3.27× | 1.22× | 8.0% | 17.9% |

With short messages the individual path already overlaps most hashing
with matrix expansion. With longer messages, two independent SHAKE256
streams can keep using both lanes after matrix expansion finishes. For
alternating lengths the batch can pair similar lengths within its window.

The Apple M2 Ultra host was heavily shared. In particular, ML-DSA-65 with
64 KiB messages took 6.6% longer than the previous batch despite saving
6.3% CPU on one worker. Its nine elapsed run medians against the previous
batch ranged from 0.69× to 1.21×. For ML-DSA-44 with 32-byte messages the
elapsed regression was 0.8%. Small differences here depend on host load.

## Prepared keys

These passes reused 64 distinct prepared keys. Both individual controls
also used prepared keys. All verification times exclude setup and teardown.

| Suite | Message bytes | vs previous batch | vs serial individual | vs parallel individual | CPU saved vs previous batch | CPU saved vs individual |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 32 | 1.04× | 2.01× | 1.10× | 4.9% | 15.5% |
| ML-DSA-65 | 32 | 1.05× | 2.08× | 1.08× | 10.4% | 13.0% |
| ML-DSA-87 | 32 | 1.07× | 2.00× | 1.08× | 12.6% | 9.1% |
| ML-DSA-44 | 65,536 | 1.09× | 6.21× | 1.55× | 8.4% | 48.1% |
| ML-DSA-65 | 65,536 | 1.11× | 5.26× | 1.64× | 8.4% | 47.1% |
| ML-DSA-87 | 65,536 | 0.99× | 4.45× | 1.50× | 7.5% | 45.1% |

Transposing the matrix during setup increased one-worker CPU time for
preparing and dropping keys by 1.0%, 2.2% and 2.4% respectively. The
prepared path is useful when signers return. The parallel threshold
remains 16 signatures. For ML-DSA-87 with 64 KiB messages the new
prepared batch took 0.7% longer than the previous one in elapsed time.

## Method

The two macOS arm64 release builds used Rust 1.99.1 and the default
features of `iroha_crypto`. Each library generated the same 64 distinct
keys per suite from FIPS seeds `[0x2a + i; 32]` for zero-based index
`i`, and signed messages filled with byte `i` before timing. The harness
checked key uniqueness and required success on every pass.

The driver loaded both libraries in one process, alternating load order
between runs. Timers ran inside Rust. The public batch calls were
`iroha_crypto::pqc_verify_batch_deterministic` and
`pqc_verify_prepared_batch_deterministic`, including input checks.
The serial and parallel controls called `soranet_pq::verify_mldsa` or
`MlDsaPreparedVerifyingKey::verify`. Parallel checks used the same
synchronous macOS dispatch loop with up to eight workers and two
signatures per work item. The CPU trials used the calling thread's CPU
clock in a single-worker Rayon pool.

After four warmup trials per case, each trial rotated the first method,
ran all methods, then repeated them in reverse order. For baseline total
`A` and candidate total `B` over the two passes, speedup is the median
of `A/B` and time saved is the median of `100 × (1 − B/A)` across trials.
The elapsed measurements used nine runs of 49 trials for short messages
and 15 for each longer workload. CPU measurements used three runs of
31 and 17 trials respectively.

Run `cargo bench -p iroha_crypto --bench signature_verification -- batch`
for encoded inputs and use the filter `prepared` for reusable keys and
setup. Run `cargo bench -p soranet_pq --bench mldsa_verify` for single-thread
pair comparisons. These repository benchmarks measure the current build
with their own sampling schedules. The before-and-after tables used the
interleaved two-build harness described above.
