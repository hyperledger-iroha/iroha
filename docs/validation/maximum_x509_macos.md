# Maximum X509 on Apple Silicon

The 2026-12-13 and 2026-12-14 JST maximum runs for the fixed-width wallet profile
`e8688e55ba38b8d2f5f42f53eafc5db0add165fe8d3594d1100a26c2550db225`
verified and **failed** the proving deadline and the phase-detail limit.
The host was a busy M1 Ultra on macOS 27.2.1 with
Rust 1.99.1, CPU and Metal. Darwin supplied no Linux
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

| Measure for `e8688e55` | 4 workers, Dec 14 | 16 workers, Dec 13 | Requirement |
|---|---:|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 | ≤9,437,184 |
| Prover seconds including self-check | 2,432.562968 | 2,258.689570 | ≤300 |
| Independent verifier call, seconds | 21.843727 | 16.824387 | |
| Entire diagnostic child, seconds | 2,485.837382875 | 2,306.810729125 | measured separately |
| Kernel child peak RSS, bytes | 4,650,401,792 | 4,442,996,736 | ≤12,884,901,888 |
| Sampled child peak RSS, bytes | 4,641,521,664 | 4,442,996,736 | ≤12,884,901,888 |
| Additional verifier-only process, replay seconds | 76.807962 | 92.132028 | |
| Unattributed share, ppm | 310 | 900 | ≤10,000 |
| Largest undivided share, ppm | 234,087 | 112,782 | ≤10,000 |

Both children exited 101 after producing receipts. The harness rejected
each record despite the phase tree's empty intrinsic findings. The largest
undivided phase was `CompositionResiduesAndFold` with 123 intervals.
At four workers its exclusive time was 569.431046581 s. Composition took
1,205.637207 s including 130.336957 s of base replay and 131.626186 s of
auxiliary replay. DEEP and FRI took 278.626965 s and query openings took
271.888540 s. The one-minute load average rose from 75.67 to 109.49.
Four workers match the release worker count alone. This diagnostic does
not authenticate the release pool, stack sizing or execution environment.

At sixteen workers its exclusive time was 254.740404629 s. The phase tree records
1,143.570577 s for composition, including 163.448615 s of base replay and
167.484785 s of auxiliary replay. DEEP and FRI took 268.820507 s and
query openings 239.135399 s. Removing the entire composition interval
would still leave over 1,100 s at these observed costs. MAIN transformed
5,798 CPU and 5,864 Metal columns. The one-minute load average rose from
45.85 to 77.98.

For both runs the retained Norito and JSON phase records separately match
the observer's copies byte for byte. Summing exclusive intervals over all
204 nodes recovers each root. The longest gap limits what sampling can
establish. The kernel high-water mark covers the entire child.

| Observation | 4 workers | 16 workers |
|---|---:|---:|
| Samples at requested 100 ms interval | 22,576 | 21,209 |
| Maximum gap, seconds | 7.428904209 | 0.278119750 |
| Phase root, seconds | 2,432.570958375 | 2,258.708329209 |
| Child wall outside root, seconds | 53.266424500 | 48.102399916 |
| Non-root regions over one percent | 19 | 24 |
| Ranked intervals | `wallet/dec14/four/costs.txt` | `wallet/restart/costs.txt` |

The rebuilt four-worker image also accepted the sixteen-worker proof
in a separate process in 69.891380 s. It used the digest-checked retained
candidate, with no proof regeneration. See `wallet/dec14/updated-replay.log`.

### Earlier `694620f9` diagnostics at sixteen workers

| Measure | Retained | Refreshed |
|---|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 |
| Prover seconds including self-check | 2,740.691666 | 2,290.758262 |
| Independent verifier call, seconds | 21.903684 | 24.873257 |
| Entire child, seconds | 2,788.430350625 | 2,351.215960833 |
| Kernel and sampled peak RSS, bytes | 5,377,703,936 | 5,443,895,296 |
| Verifier-only process, replay seconds | 101.734864 | 90.773373 |
| Unattributed share, ppm | 289 | 751 |
| Largest undivided share, ppm | 133,823 | 120,868 |

On the two earlier images the largest exclusive times were 366.771564252
and 276.883749412 s.
The refreshed run spent 1,059.222023 s in composition, including 159.666409
and 170.225651 s of base and auxiliary replay. DEEP and FRI took 313.159915 s
and query openings 239.046127 s. The observed MAIN transforms used 5,798
CPU and 5,864 Metal columns. Nested measurements and GPU command intervals
overlap. The one-minute load averages went from 58.11 to 100.24 and from
56.17 to 83.94 respectively. These measurements cannot isolate a speedup.

The paired row path prepares one public SHA3 prefix per initialization
and reads adjacent row elements together. Quotient stripe folding overwrites
the initial lanes directly, clears the uncovered tail and accumulates every
masked wrap in order. The latter is a replay transform step, separate from
the measured `CompositionResiduesAndFold` interval.

## Component checks

Both current images and the earlier refreshed image matched the scalar row root, frontier and selected
openings for 4,194,304 synthetic rows, eight columns and one or four
workers. All matched portable SHA3-384 with `aarch64_sha3` selected. Five
explicit Metal tests checked masked replay, quotient tails, fused sampling,
selected evaluation and joined four/eight-column output against CPU results.
See `wallet/dec14/four/{components,backend,metal}.log` and the corresponding
`wallet/restart/` and `resumed/` logs. The tests compare the accelerated components with their scalar
references. A full scalar-only run of the current maximum remains outstanding.

The native log19 fold matched the simple serial reference at one, four
and sixteen workers. In several runs the reference was faster. A separate
local experiment compared the production fold bodies from `f6df6c2b` and
the refreshed source with identical field operations, a 1,816-term suffix
and dirty destinations. Each width and worker count used a warm-up and
12 alternating-order pairs of 16 column folds per variant. All 144 measured
outputs agreed with the serial recurrence. For eight-column batches the
ratios of summed process CPU ticks (refreshed/prior) were 0.919, 0.965
and 0.959 respectively. Wall ratios were 0.755, 1.037 and 0.962. For one
column at sixteen workers the wall ratio rose to 1.209. See
`resumed/fold/{extract.py,driver.rs,paired.csv,analyze.py}`. The isolated
comparison and contended full runs cannot establish a reliable end-to-end
gain or justify changing the worker policy.

## Source and custody

Both current images were built on dirty `optimizations` at
`9fa2550164f5ebb9fdb798fee15072695fdb9183`. An independent reconstruction
of all 36 captured fields matched the compiled profile. Only Projection
field 33 changed from `694620f9`. The engine pin changed during the first build
and the executable contains the new rejection test. Two test-only expected
digests in `stark/registration_phase_tests.rs` changed separately after
compilation began. The sixteen-worker executable has the earlier test expectations.
A restart interrupted the first attempt. The same SHA-256-checked image
ran under `wallet/restart/` with a concurrent merge of
`36d91d32ddfac997c2f0278a4a9523f510146154`. The 293-path restart manifest
includes the updated test file. All listed hashes matched at launch and
finish. The four-worker build used the updated test file throughout. Both
deterministic proof digests reproduced and the optimized `zk_x509` suite
ran 1,525 passing tests with 134 ignored. The same 293 paths matched before
and after the build and the four-worker run. This comparison does not cover
every transitive build input.

The retained image came from dirty `optimizations` at initial HEAD
`f6df6c2b37342556792c3dc94f69244473c4f7e2` plus local changes.
The 293-path input list covers Cargo files and selected privacy sources.
Six files with test changes differed at reuse. It is a scoped identity,
without a clean checkout or whole-build source custody. Interrupted attempts
provide no measurement. The owner-local evidence paths are
relative to the run collection and contain no private witness.

The refreshed build began at `e2a7d29855d903576b90796e25938ff857df27cb`
with local edits. The checkout moved to `f23bfb06415c313bd4596f8534d894cc2a209740`
during compilation. After a host restart the same binary ran to completion
under `resumed/`. Compared with the prebuild list, the lockfile and
`relation/signed_transport_tests.rs` differed at restart. Only the lockfile
changed within that scoped list during the completed run. The 17 Rust
files edited for this work matched throughout. Other dependencies and the
checkout changed concurrently. Neither run qualifies a clean candidate.

| Artifact | SHA-256 |
|---|---|
| `wallet/dec14/four/privacy-release` | `135d78d3927cdaffe8cf1c2b8b1627d859e7f081e2ea2d9cf7ab7cbd5870da44` |
| Public proof under `wallet/dec14/four/public/` | `abcce08b7bde93e9aaae44d306d08892e300f5baac76b836d47bbccfa260b6d3` |
| `wallet/dec14/four/harness/run-20261213t163531z-41129-c97eddd5/report.json` | `43128dc671ae874a91250a70ae2481e381938494a6991d762b8efc4ae3101deb` |
| `wallet/pin-inputs.sha256` after the pin change | `a8ca98653284999c8e5be652d92144de7a420fd97cbbeeee23d539f8a0b41176` |
| `wallet/restart/inputs.sha256` | `e26f6342ef7219d85d239a5c911aa6d63ee796a0c77a9faf539f20402c355f71` |
| `wallet/restart/privacy-release` | `4fb07f879b2a5df3a22fc47d48ade9ebff256283e2c75ad4988df82e6c27d047` |
| Public proof under `wallet/restart/public/` | `2336d9cca845a7b6f8c50a3768381cdc02d8139b963d325f2c353ecba294bee0` |
| `wallet/restart/harness/run-20261213t112128z-5124-79813ee8/report.json` | `52ac082c8ea8ad024900dbb6f475b5a23a0bbbdd5c5c289401d5688c6e6f1bf7` |
| `inputs-candidate.sha256` | `0aa92b6b23f98eee04b0afe40c39182d22c8bce041d7b314814f0b2874ad4d08` |
| `retained-run/privacy-release` | `7ea038cfdd4268a063c256ff6270cf820892575fbf82076a54663a6ff4a6a432` |
| Public proof under `retained-run/public/` | `23f5944f2e6cdbed7c9cd229df019402ed7400a38eb2ece15bfe31c9c34994be` |
| `retained-run/harness/run-20261213t011943z-5674-9aafbabc/report.json` | `ad4e7c4fb98210567ded60060cde9fd6cc1c089319f0e4c9a39fdc599ec94280` |
| `current/inputs.sha256` before the refreshed build | `517108bb9b4b43073022bcdbdac927134c6943a38e4f07e8d3a1bedba7d3e600` |
| `resumed/inputs.sha256` at restart | `009ef654a6b36362b3059087d502fac1dda9b1318bb5ff29e462087bac1d0f50` |
| `resumed/privacy-release` | `a2f149e2b76b6110d75185454c477ee49349895dead469bb3dc77b754dd02d84` |
| Public proof under `resumed/public/` | `48c3218e1ff1b7351b7a1037ee0a4a6f9e7e6c5f745f1e14014f8baa6d3f5e8c` |
| `resumed/harness/run-20261213t070215z-4298-b60afbf3/report.json` | `cd3b5274ed1966400b9d543ebcbf2c00767a36d29c9721fc1c49d41c06839b9d` |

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
