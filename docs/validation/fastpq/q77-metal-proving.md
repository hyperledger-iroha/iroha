# FASTPQ q77 Metal proving on Apple M4 Max

This comparison uses the fixed-SMT q77 fixture. The CPU and required-Metal policies commit
the same trees, and the CPU performs the polynomial arithmetic and verifies the proof in
both cases. An earlier measurement of this fixture took 44.526 s on CPU with default
features and 363.804 s in the accelerated build with Metal required. [Earlier proof and
replay measurements](q77-cpu-replay.md)

## Complete proof comparison

The baseline is the accelerated FASTPQ test executable from commit
`23efb15b9f5effa7d0705fdd11fdc0b341a263aa` (SHA-256
`13cbabf40f111c5bfe6a4b3873752a445f0a152905d5dd718242ce06616c6257`). The revised
executable (SHA-256 `45ba753130abbe5c895ceed8d58191cea12098a138230bed72fbb63eefd84d4f`)
linked the edited crate against the accelerated Cargo fingerprint's existing dependencies.
Both used rustc 1.99.1, the workspace test profile with FASTPQ at optimization level 2,
and the `simd,fastpq-gpu` features. Each proof ran in a fresh process with eight Rayon
workers. Construction time starts after witness preparation and includes producer
self-verification. Process RSS and retired instructions span the entire test, including
the subsequent checks.

| Run | Execution policy | Construction and self-check | Peak RSS | CPU instructions retired | Involuntary context switches |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | Previous required Metal | 2,434.093 s | 932,282,368 B | 2,491,957,939,121 | 9,621,624 |
| 2 | Revised CPU | 196.921 s | 890,454,016 B | 3,089,485,032,482 | 709,611 |
| 3 | Revised required Metal | 461.901 s | 1,003,192,320 B | 1,743,644,934,318 | 1,893,574 |
| 4 | Revised required Metal | 301.609 s | 1,038,221,312 B | 1,750,517,842,887 | 2,249,788 |
| 5 | Revised CPU | 505.119 s | 853,311,488 B | 3,112,732,921,616 | 2,467,964 |

All five runs produced exactly the same 484,374-byte proof, SHA-256
`bcfb9fe7ff6b3f7ae6fb7148c5e6e85f5395852678917dc75529a6ef3313f728`. A fresh verifier
accepted the artifact and rejected five altered statements. The revised Metal runs
finished 5.27× and 8.07× faster than the heavily loaded baseline run. They retired
29.8–30.0% fewer CPU instructions, and peak RSS increased by 67.6–101.0 MiB.

The CPU and Metal wall-time ranking reversed when the run order reversed. The same
baseline executable had previously completed in 363.804 s. This shared workstation showed
millions of involuntary context switches in several runs. The measurements establish a
reduction in host CPU work and device time for this fixture. A stable whole-proof
CPU-to-Metal latency ratio would require a controlled host.

Two short stack samples during the revised trace-row commitment found the calling thread
waiting for parallel frame preparation as well as submitting Metal work. The commitment
geometry still requires preparing 34.47 million canonical bodies and staging about 23.55
GiB of body bytes on the host. The CPU path packs and hashes within its workers, and the
Metal path still waits for each device command. The samples describe the trace commitment
and do not apportion the entire proof time.

## Where the time went

The old SHA3 shader accessed a per-job array in Metal device memory throughout each
Keccak-f[1600] permutation. Its optimized Apple compiler intermediate representation
contains 186 volatile device-word loads and 86 stores per round, across 24 rounds. Every
proof hashes millions of messages, and each 2,489-byte row message crosses the 136-byte
sponge rate repeatedly. These instruction counts describe the intermediate representation.
Physical memory traffic depends on the GPU and its caches.

The revised shader holds the 25 sponge lanes in named scalars through all 24 rounds. The
cycle of 24 non-origin lanes lets rho and pi update in place. Each chi row needs only two
saved inputs. In the compiled intermediate representation, the round loop reads a public
constant and makes zero volatile device-memory accesses. Device scratch uses adjacent
addresses for adjacent workers. The kernel now needs 25 scratch words per job and clears
all 25 after digest emission. Removing 35 unused words saves 2.19 MiB per full submission.

The host also built five shared Metal buffers per batch, packed the message bodies byte by
byte, then waited for every command to finish. It now binds five aligned regions of one
shared arena, copies each canonical message body directly, and batches up to 8,192 jobs.
CPU batches remain capped at 1,024. Immutable transcript prefixes are borrowed during
frame preparation. The host publishes digests only on confirmed completion and retains the
entire mapping on uncertain completion.

| q77 commitment | Previous submissions | New submissions |
| --- | ---: | ---: |
| Trace rows | 16,320 | 2,040 |
| Paired quotient | 16,256 | 2,032 |
| Initial FRI layer | 1,016 | 127 |
| Next four FRI layers combined | 508 | 508 |
| Terminal layer | 1 | 1 |
| **All commitments** | **34,101** | **4,708** |

These counts follow the production stripe geometry. Seven opening-regeneration batches and
one cold known-answer test bring the totals to 34,109 and 4,716. A full row batch occupies
24,133,632 bytes of page-rounded shared backing, within the pool's 32 MiB per-allocation
retention cap. The planner charges the 64 MiB idle pool alongside the largest active
phase. The complete fixed-SMT fixture still admits at 1,011,605,896 payload bytes and
34,692,852 hashes under both execution policies. [DEEP resource
contract](../../../specs/fastpq_deep_protocol_contract.md)

## Isolated SHA3 measurements

Both sources were rebuilt with Apple Metal 32023.922. The harness hashed 16,384 synthetic
bodies per workload with the exact q77 frame lengths and a 4,664-byte prefix at sponge
position 40. Each entry is the median sum of command-buffer GPU durations from four
alternating runs per kernel. All returned digests matched an independent CPU reference.
Both scratch allocations started poisoned, were zero after completion and retained their
adjacent guard words.

| Frame | Old kernel, 1,024 jobs/command | New kernel, 1,024 jobs/command | Old kernel, 8,192 jobs/command | New kernel, 8,192 jobs/command |
| --- | ---: | ---: | ---: | ---: |
| Parent, 152 B | 25.352 ms | 2.049 ms | 5.741 ms | 0.516 ms |
| Paired quotient, 175 B | 26.588 ms | 3.263 ms | 5.931 ms | 0.563 ms |
| Trace row, 2,489 B | 62.162 ms | 11.272 ms | 13.199 ms | 1.563 ms |

This sweep took 4.79 s with exclusive FASTPQ GPU use. At 8,192 jobs per command the
revised row measurements ranged from 1.525 to 1.629 ms. A second sweep overlapping
baseline proof commands gave row medians of 16.223 and 1.865 ms at the same width. These
timings exclude normal host-side framing, staging and erasure. Two independent native
builds produced the same 145,262-byte library, SHA-256
`d1df1750e5f3736c0f19666782f4720341c9fd70e17abdf182582dc201e75f75`. All 16 pipelines
loaded on this M4 Max. [Artifact and tool
identities](../../../crates/fastpq_prover/metal/compiled/aarch64-apple-darwin/provenance.json)

## Verification

The accelerated library suite passed 1,544 tests. Its 66 ignored tests include
hardware-specific and extended workloads. Separate native runs checked the compiled
pipeline inventory, SHA3 continuation boundaries, all oracle types, digest order across an
8,192-job submission and three-job tail, scratch erasure with sentinel padding, exact-root
transforms, BN254 and Digest384. The artifact, toolchain and compact resource checks
passed all 76 Python tests.

The default-feature package passed 1,382 tests, including 69 integration tests and
seven doctests, with 44 ignored. This run compiled the revised FASTPQ sources in an
isolated warm build using the committed `iroha_crypto` from the baseline revision.
A concurrent edit in that dependency had blocked the initial checkout build on the
workspace's `trivial_casts` lint. After that dependency was corrected, the accelerated
FASTPQ library also passed `cargo check --locked --offline` in the live checkout.

## Reproduction

Build the accelerated library tests and assign the executable path Cargo prints to
`fastpq_test_bin`. Run each policy in a new process with the same Rayon worker count.

```sh
cargo iroha-fast --zero-debug --no-incremental -- test -p fastpq_prover \
  --features simd,fastpq-gpu --lib --no-run
for policy in native required_metal; do
  RAYON_NUM_THREADS=8 /usr/bin/time -l "$fastpq_test_bin" --ignored --exact --nocapture \
    "backend::deep_prover::tests::complete_${policy}_masked_deep_producer_roundtrip_and_statement_rejection"
done
FASTPQ_TEST_FIXED_SMT_ARTIFACT="$PWD/dist/fastpq-proof-diagnostics/seeded-fixed-smt-bcfb9fe7ff6b3f7ae6fb7148c5e6e85f5395852678917dc75529a6ef3313f728.bin" \
  "$fastpq_test_bin" --ignored --exact \
  backend::deep_prover::tests::diagnostic_artifact::captured_seeded_child_verifies_without_reproving
```
