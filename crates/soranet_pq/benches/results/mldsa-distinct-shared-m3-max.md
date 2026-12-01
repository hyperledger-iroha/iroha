# Distinct-key ML-DSA verification on a shared M3 Max

The scheduling change reduced verification latency for 128-byte messages on
all three parameter sets. The 32-coefficient NEON tail improved ML-DSA-87
at every measured length. The six-round Keccak permutation took longer in
all nine comparisons with the tail. A fifth experiment kept two matrix
states in registers across five squeezes. It showed mixed results and took
longer for ML-DSA-44 at all three lengths. The verifier therefore uses the
library permutation with the NEON tail. A Wallet XCTest shared the Apple M3
Max during these runs.

## Incremental latency

Each verification decoded one of 64 distinct encoded public keys and checked
a valid signature with the context `bench`. Runs rotated suites and message
sizes. Each table entry is the median latency reduction over 35 quartets, with
the number of runs whose median favored the trial in parentheses. A negative
percentage means the trial took longer. For each of seven runs, five ABBA or
BAAB quartets timed 512 verifications per window. Each quartet contributes
`100 × (1 − (B₁ + B₂)/(A₁ + A₂))` from thread CPU time per verification.
[Raw quartets](mldsa-distinct-shared-matched-quartets.csv) · [Reproduction instructions](../compare/README.md)

| Increment from specified control | Message bytes | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| --- | ---: | ---: | ---: | ---: |
| Two-block scheduling | 64 | +0.09% (4/7) | +0.20% (5/7) | -0.08% (2/7) |
| Two-block scheduling | 128 | +0.88% (7/7) | +0.41% (5/7) | +0.48% (7/7) |
| Two-block scheduling | 201 | -0.25% (2/7) | -0.14% (3/7) | -0.05% (2/7) |
| Buffered challenge sampling | 64 | +0.11% (3/7) | +0.19% (3/7) | +0.00% (2/7) |
| Buffered challenge sampling | 128 | +0.02% (4/7) | -0.19% (2/7) | -0.09% (2/7) |
| Buffered challenge sampling | 201 | +0.26% (4/7) | +0.45% (5/7) | -0.13% (2/7) |
| 32-coefficient NEON tail | 64 | -0.23% (1/7) | +0.37% (5/7) | +0.42% (7/7) |
| 32-coefficient NEON tail | 128 | +0.19% (4/7) | +0.24% (5/7) | +0.75% (7/7) |
| 32-coefficient NEON tail | 201 | +0.46% (5/7) | -0.06% (3/7) | +0.51% (7/7) |
| Six-round Keccak | 64 | -0.74% (0/7) | -0.38% (3/7) | -0.77% (1/7) |
| Six-round Keccak | 128 | -1.14% (0/7) | -0.42% (1/7) | -0.44% (1/7) |
| Six-round Keccak | 201 | -1.06% (0/7) | -0.89% (0/7) | -0.57% (0/7) |
| Five resident squeezes | 64 | -0.50% (1/7) | -0.03% (4/7) | +0.60% (5/7) |
| Five resident squeezes | 128 | -0.86% (0/7) | +0.20% (3/7) | -0.06% (3/7) |
| Five resident squeezes | 201 | -0.71% (2/7) | -0.01% (3/7) | -0.07% (3/7) |

The rebuilt control and subsequent images used Rust 1.99.1,
`-Copt-level=3 -Ccodegen-units=1 -Cembed-bitcode=no`, the same dependency
artifacts, timing drivers and corpus. The scheduling, sampling and tail
changes were measured in succession. Both alternative permutations were
measured against the same tail image.
The tail comparison isolated the matrix decoder from signing-only changes
at its source revision.

| Study in raw CSV | Source revision or private source-tree SHA-256 prefix | Control image SHA-256 prefix | Trial image SHA-256 prefix |
| --- | --- | --- | --- |
| schedule | `2a05813aef` | `4f7cb0a8ec4ff3e3` | `9698629413ae1010` |
| challenge | `3e8ae58229` | `9698629413ae1010` | `33285c6fafb977e3` |
| tail | `a21d2b46fe` | `33285c6fafb977e3` | `e7d2134e24934333` |
| six | `5e81f41548` | `e7d2134e24934333` | `a400c627c448b37c` |
| fused | private tree `c318e9858465c826` | `e7d2134e24934333` | `5a5a3c3276ba4348` |

## Retained binary comparison

The previously published measurements for the retained image
`bfa86a2e4b2e694f` were 17.948, 26.773 and 42.902 µs. Each cell below gives
the retained and trial images remeasured in the same process, in thread CPU
microseconds per verification, then the reduction relative to that live
control. Each run timed nine alternating passes of 64 distinct keys with
128-byte messages. The reported time is the median of seven per-run medians.
The historical shim recorded `-Copt-level=3`. The extra code-generation
flags for the rebuilt shims make the adjacent-image comparisons above the
appropriate estimate of each individual change.
[Raw historical pairs](mldsa-distinct-shared-historical-pairs.csv)

| Trial | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| --- | ---: | ---: | ---: |
| Two-block scheduling | 14.234 → 14.277 (-0.30%) | 21.367 → 21.888 (-2.44%) | 34.294 → 35.249 (-2.78%) |
| Buffered challenge sampling | 13.977 → 14.025 (-0.34%) | 21.333 → 21.903 (-2.67%) | 34.311 → 35.395 (-3.16%) |
| 32-coefficient NEON tail | 14.083 → 14.240 (-1.11%) | 21.365 → 21.891 (-2.46%) | 34.329 → 35.203 (-2.55%) |
| Six-round Keccak | 14.169 → 14.310 (-0.99%) | 21.645 → 22.511 (-4.00%) | 34.845 → 35.982 (-3.26%) |
| Five resident squeezes | 14.893 → 14.992 (-0.66%) | 22.495 → 23.025 (-2.36%) | 36.027 → 37.205 (-3.27%) |

## Permutation profiles and storage

Each image warmed up on 64 keys, then ran the 128-byte verification workload
for seven seconds. A one-second stack sample counted the main-thread leaf
samples in the library or custom two-state Keccak-f permutation. Each cell
gives kernel samples divided by all main-thread samples. The counts file
includes the SHA-256 digest of each original trace.
[Profile counts by kernel](mldsa-distinct-shared-keccak-profiles.csv)

| Image | ML-DSA-44 | ML-DSA-65 | ML-DSA-87 |
| --- | ---: | ---: | ---: |
| NEON tail | 358/758 (47.2%) | 417/760 (54.9%) | 445/755 (58.9%) |
| Six-round Keccak | 371/759 (48.9%) | 396/756 (52.4%) | 439/759 (57.8%) |

The six-round linked verifier image measured 942,280 bytes against 942,232
bytes for the NEON-tail control. The deepest observed stack writes on the
same 64-key corpus were 19,192, 21,288 and 25,432 bytes for both images.
The six-round build passed 117 native and 110 portable focused tests. Both
images matched all expected verdicts on 576 frozen signatures and 225
external NIST ACVP pure-message cases (189 accepts and 36 rejects).

The five-squeeze experiment also matched those 801 verdicts on both images
and passed 118 native and 110 portable focused tests. Its linked verifier
measured 942,520 bytes, 288 bytes larger than the tail control. For 128-byte
messages its deepest observed stack writes were 19,176, 21,272 and 25,416
bytes respectively, 16 bytes below the control on each suite.
