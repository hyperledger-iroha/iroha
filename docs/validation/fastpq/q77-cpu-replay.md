# FASTPQ q77 CPU proving and replay

On November 30, 2026, the FASTPQ prover from commit
`984483aef7ee3622ad84cfb8d91290d9d0cb9167` and the first optimized version
each generated the frozen q77 proof twice on an Apple M4 Max. All four outputs
matched the tracked 484,312-byte proof by length and SHA3-256. The optimized
verifier also passed the independent replay and binding-mutation test.
[Frozen proof pin](../../../fixtures/fastpq/q77-frozen-transcript-proof.json)

## Complete proof

Each run used a fresh process, eight Rayon workers and the same fixed test seed.
Both executables used rustc 1.99.1, the workspace test profile with FASTPQ at
optimization level 2, the same linker flags and the same compiled dependency
libraries. The baseline used the committed FASTPQ source and the working
tree's dependencies. The measured interval includes witness creation, proving,
self-verification, another bounded verification, hashing and writing the proof.
The counters come from macOS `/usr/bin/time -l`.

| Run order | FASTPQ source | Wall time | Peak RSS | Instructions retired | CPU cycles |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | Baseline | 21.55 s | 1,120,092,160 B | 3,116,161,007,798 | 591,355,170,082 |
| 2 | Optimized | 23.50 s | 1,096,974,336 B | 3,039,123,563,504 | 571,809,357,126 |
| 3 | Optimized | 24.75 s | 1,097,777,152 B | 3,039,447,415,179 | 572,512,166,523 |
| 4 | Baseline | 27.12 s | 1,118,011,392 B | 3,117,073,404,377 | 595,992,314,156 |

The optimized runs averaged 2.48% fewer retired instructions, 3.62% fewer CPU
cycles and 20.67 MiB less peak RSS. Wall times overlap. Two runs per version
on this shared host support no reliable estimate of latency improvement.

## Arithmetic and memory

Separate single-thread benchmarks used optimized standalone Rust builds of the
field and evaluation routines at optimization level 3. Both checked the new
outputs against their previous implementations before timing. Across eleven
alternating batches, median thread CPU time per quartic inversion fell from
8,727 ns to 444 ns on 4,096 dense inputs. Evaluating eight full-length masked
columns at both out-of-domain points fell from 26.340 ms to 2.791 ms. The
corresponding ignored Rust tests are `benchmark_quartic_inverse_against_frobenius`
and `benchmark_masked_ood_against_horner`.

The fixed replay payload charge fell from 499,885,600 to 320,579,104 bytes.
The producer validates all 342 physical cells, keeps the 301 committed cells
and interpolates them in place. The 171 MiB saving applies to that replay
budget. The proof has the same persisted bytes and the measured process peak
includes other proving phases. [DEEP protocol contract](../../../specs/fastpq_deep_protocol_contract.md)

## Further CPU and memory changes

The next comparison starts from the optimized source above. Retaining the
odd internal Merkle levels and root reduces the seven caches, including their
full write-coverage maps, from 557,015,408 to 372,066,160 bytes. This saves
176.38 MiB of temporary prover storage. A skipped internal sibling needs one
hash of two retained children. The preflight budgets up to 2,336 additional
parent hashes across the seven trees.

On the ordinary preflight test statement, the complete producer payload
charge fell from 1,196,554,962 to 1,011,605,826 bytes. Its hash-call allowance
rose from 34,690,516 to 34,692,852. Both figures come from the same
`whole_attempt_preflight_binds_every_budget_before_entropy_or_private_allocation`
test, which also checks rejection one unit below the required limits.

Two isolated measurements on the M4 Max used alternating execution order
and checked outputs against the preceding implementations.

| Operation | Previous median CPU time | New median CPU time |
| --- | ---: | ---: |
| Forward Goldilocks FFT, 4,096 values | 79.1 µs | 62.2 µs |
| Forward Goldilocks FFT, 65,536 values | 2.163 ms | 1.832 ms |
| Forward Goldilocks FFT, 262,144 values | 9.887 ms | 8.876 ms |
| Verifier DEEP composition, preparation and all 77 queries | 5.553 ms | 0.177 ms |

The FFT medians use eleven single-thread batches with Rust optimization
level 2 and debug assertions disabled. The verifier medians use nineteen
paired samples with dense canonical inputs. The verifier prepares 9,632 bytes
of public weights once. Each query reuses the weighted OOD interpolation
and evaluates four base-field dot products.

Scalar SHA3 framing now measures the Norito frame, writes its payload once
into the exact clearing buffer and fills in the header with the checksum of
the emitted bytes. Prepared SIMD and Metal frames reuse the measured length.
Inside a bounded Norito encoding scope, the private writer preserves the
codec's admission checks. Tests cover all three ambient layouts, length
mismatches and propagation of a bounded encoder refusal.

### Complete proof comparison

The previous and current FASTPQ sources were linked against the same rebuilt
dependencies with the same compiler and flags. The comparison ran four fresh
processes per version in the order below. Each process rebuilt the seeded
proof, and all eight resulting files matched the tracked SHA3-256 and length.
The independent binding-mutation verifier also passed on the current proof.
The SHA-256 of the previous test executable was
`3da3bf18063ceb12f7fd2792943e03f7857455309629d6e602a8a20464868654`.
The current executable's SHA-256 was
`dba0eaf3ab4cc48ae65e1c482d2771c4565a7de231c780a4c0acefb33db0b093`.

| Run | FASTPQ source | Wall time | Peak RSS | Instructions retired | CPU cycles |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | Previous | 73.06 s | 1,096,630,272 B | 3,044,103,079,142 | 606,299,367,278 |
| 2 | Current | 38.68 s | 910,704,640 B | 2,618,237,144,427 | 517,359,963,492 |
| 3 | Current | 37.09 s | 909,033,472 B | 2,617,504,129,330 | 507,993,408,933 |
| 4 | Previous | 37.97 s | 1,095,352,320 B | 3,042,534,126,071 | 573,523,050,252 |
| 5 | Current | 68.18 s | 892,747,776 B | 2,616,184,834,496 | 522,493,257,867 |
| 6 | Previous | 49.96 s | 1,100,808,192 B | 3,040,314,392,868 | 592,917,485,172 |
| 7 | Previous | 54.07 s | 1,096,630,272 B | 3,040,302,408,682 | 603,721,708,425 |
| 8 | Current | 37.32 s | 910,147,584 B | 2,615,184,699,244 | 511,187,402,521 |

The current version averaged 13.97% fewer instructions, 13.36% fewer CPU
cycles and 182.82 MiB less peak RSS. Elapsed times overlapped on the shared
host. These runs establish reduced CPU work and memory for this fixture.

### Cross-backend verification

On the same M4 Max, a build with `simd,fastpq-gpu` used the CPU policy and
reproduced the frozen 484,312-byte proof with NEON enabled. The native SIMD
scratch-erasure test passed. Required Metal SHA3 continuation tests and leaf
batches for every oracle matched the scalar reference.

A second fixed-SMT fixture produced identical 484,374-byte proofs under CPU
and required Metal execution. Both had SHA-256
`bcfb9fe7ff6b3f7ae6fb7148c5e6e85f5395852678917dc75529a6ef3313f728`.
A separate verifier process accepted the retained proof and rejected the five
changed statements. Construction including self-verification took 44.526 s
on CPU and 363.804 s with Metal required in these single runs. Metal handled
the bulk digest operations. The CPU handled the polynomial arithmetic.
The subsequent [Metal profiling and proof comparison](q77-metal-proving.md)
measured the effect of revising the SHA3 kernel, staging and dispatch width.

## Reproduction

Build each library test executable with the workspace wrapper and use the path
Cargo prints. The comparison uses eight Rayon workers and a fresh process per run.

```sh
cargo iroha-fast --zero-debug --no-incremental -- test -p fastpq_prover --lib --no-run
RAYON_NUM_THREADS=8 /usr/bin/time -l "$fastpq_test_bin" --ignored --exact --nocapture \
  backend::deep_fixture::frozen_tests::seeded_proof_under_the_frozen_transcript_is_built_and_retained
"$fastpq_test_bin" --ignored --exact \
  backend::deep_fixture::frozen_tests::a_real_proof_fails_under_every_changed_reordered_or_omitted_bound_element
```

The second test checks the retained proof against the tracked pin, verifies it
under the original context and exercises rejection under modified bindings.
