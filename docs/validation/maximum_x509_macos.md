# Maximum X509 on Apple Silicon

The 2026-12-13 engineering diagnostic for profile
`694620f9af23d340e017f201ac25aebe7bc15d36eef90ddb16220e2a3a1fb018`
completed with a valid proof and **failed** the proving deadline and the
phase-detail limit. The host was a busy M1 Ultra on macOS 27.2.1 with
16 Rayon workers, Rust 1.99.1, CPU and Metal. Darwin supplied no Linux
hard/soft 32 GiB `RLIMIT_AS` evidence. See the [Intel record](maximum_x509_intel.md)
for a different source and profile.

## Full child and independent replay

The maximum fixture uses 49 MAIN registrations and compact CA, three
certificates, a 64-entry CRL, a 20-byte maximum serial, four disclosures,
membership and ownership. Both domains use 136 queries. The prover's own
check, a new verifier call over the complete proof, wrong genesis, all
32 separate nonce-byte changes, last-byte corruption and transform-family
coverage ran before the final 300-second assertion. A separate verifier-only
process used the same implementation and retained public bytes. It did
not regenerate the proof. This is distinct from independent security review.

| Measure | Retained image | Requirement |
|---|---:|---:|
| X5S1 bytes | 9,436,144 | ≤9,437,184 |
| Prover seconds including self-check | 2,740.691666 | ≤300 |
| Independent verifier call, seconds | 21.903684 | |
| Entire diagnostic child, seconds | 2,788.430350625 | measured separately |
| Child peak RSS, kernel and sampling, bytes | 5,377,703,936 | ≤12,884,901,888 |
| Additional verifier-only process, replay seconds | 101.734864 | |
| Unattributed share, ppm | 289 | ≤10,000 |
| Largest undivided share, ppm | 133,823 | ≤10,000 |

The child exited 101 after producing the receipt. The harness rejected
the record despite the phase tree's empty intrinsic findings. Composition
took 1,237.666751 s including 366.789762 s across 123 residue and fold
intervals. Their exclusive time was 366.771564252 s. Base and auxiliary
composition replay took 170.863207 and 172.195933 s. Query openings took
323.702932 s. Nested measurements and GPU command intervals overlap.
The one-minute load averages at start and finish were 58.11 and 100.24.
These measurements cannot isolate a speedup.

The paired row path prepares one public SHA3 prefix per initialization
and reads adjacent row elements together. Quotient stripe folding overwrites
the initial lanes directly, clears the uncovered tail and accumulates every
masked wrap in order. The latter is a replay transform step, separate from
the measured `CompositionResiduesAndFold` interval.

## Source and custody

The retained image came from dirty `optimizations` at initial HEAD
`f6df6c2b37342556792c3dc94f69244473c4f7e2` plus local changes.
The 293-path input list covers Cargo files and selected privacy sources.
Six files with test changes differed at reuse. It is a scoped identity,
without a clean checkout or whole-build source custody. Interrupted attempts
before this run provide no measurement. The owner-local evidence paths are
relative to the run collection and contain no private witness.

| Retained artifact | SHA-256 |
|---|---|
| `inputs-candidate.sha256` | `0aa92b6b23f98eee04b0afe40c39182d22c8bce041d7b314814f0b2874ad4d08` |
| `retained-run/privacy-release` | `7ea038cfdd4268a063c256ff6270cf820892575fbf82076a54663a6ff4a6a432` |
| Public proof under `retained-run/public/` | `23f5944f2e6cdbed7c9cd229df019402ed7400a38eb2ece15bfe31c9c34994be` |
| `retained-run/harness/run-20261213t011943z-5674-9aafbabc/report.json` | `ad4e7c4fb98210567ded60060cde9fd6cc1c089319f0e4c9a39fdc599ec94280` |

To reproduce, build the locked release libtest for `iroha_core_privacy`.
Use an existing absolute `IROHA_X509_PUBLIC_OUTPUT_ROOT` outside the checkout
and harness, with a separate output directory for the observer. The local
`maximum.zsh` records the invocation and checks that both exact ignored tests
exist. Under `privacy_engines::zk_x509::engine::prover_diagnostic` run
`maximum_structural_credential_proof_with_retained_public_receipt` through
`scripts/zk_resource_harness.py run` with a 100 ms interval, 12 GiB RSS and
10,000 ppm phase-detail limits. Independently run
`retained_public_maximum_candidate_replays_without_prover` with
`IROHA_X509_PUBLIC_CANDIDATE` naming the digest-checked unverified file.
Each invocation selects exactly one test and one libtest thread. The
external observation window lets the child finish after a missed deadline.
It does not change the assertion, holder release policy or consensus gate.
