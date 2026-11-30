# Generator folds in the masked five-kind wallet

Control tree `8b76be9b1ff79c98b58fa737118151e038535e1b` and signed candidate `8e2f9d74b3c3072ab57d259b408bc4053d793832` ran the same signed wallet program with the quartic fold mask. Each fresh process installed two independent engines, bootstrapped both wallets, loaded 100 and sent 10 out and back. Both recipients verified the fresh 10,231-byte Payments. Final balances were 100 and 0.

Across four profiled pairs the primary generator folds saved 2.183 CPU-seconds per wallet round trip (9.81%) after charging both cold table builds. Simultaneous full-wallet CPU improved in all four pairs. Sequential CPU improved in four of eight pairs across two cohorts, with a 3.67% saving in the first cohort and a 0.71% increase in the confirmation.

## Full wallet round trip

Four matched pairs ran sequentially with six Rayon workers. Four more ran simultaneously with three workers per process. The 16 timed processes verified 32 distinct Payments on the same shared Apple M4 Max with profiling off. Elapsed time covers the first installation through the final Receive. Process CPU sums user and system time from launch through exit. Positive savings indicate a faster candidate.

| Comparison | Metric | Baseline mean (s) | Candidate mean (s) | Mean saved (s) | Reduction | Candidate lower |
|---|---|---:|---:|---:|---:|---:|
| Sequential | Process CPU | 366.471 | 353.034 | +13.437 | +3.67% | 3/4 |
| Sequential | Elapsed | 489.515 | 465.023 | +24.492 | +5.00% | 3/4 |
| Simultaneous | Process CPU | 284.201 | 281.038 | +3.164 | +1.11% | 4/4 |
| Simultaneous | Elapsed | 230.914 | 229.181 | +1.734 | +0.75% | 4/4 |

Cells below give baseline / candidate seconds. Overlap is the shared fraction of the longer process lifetime in each simultaneous pair.

| Pair | First arm | Sequential CPU | Sequential elapsed | Simultaneous CPU | Simultaneous elapsed | Overlap |
|---:|---|---:|---:|---:|---:|---:|
| 1 | Baseline | 369.627 / 363.123 | 583.612 / 434.416 | 301.838 / 299.028 | 291.709 / 291.223 | 99.83% |
| 2 | Candidate | 369.108 / 377.803 | 696.135 / 913.633 | 280.004 / 276.826 | 209.235 / 206.863 | 98.90% |
| 3 | Candidate | 364.440 / 350.219 | 332.954 / 188.173 | 276.823 / 273.362 | 165.981 / 164.862 | 99.32% |
| 4 | Baseline | 362.708 / 320.991 | 345.359 / 323.871 | 278.140 / 274.935 | 256.732 / 253.775 | 98.84% |

In sequential pair 2 the candidate took 8.694 more CPU-seconds and 217.498 more elapsed seconds. The one-minute host load averaged 258.7 during that candidate arm and 403.7 during its control arm. The comparison does not isolate the cause of this reversal.

Mean peak resident memory (baseline / candidate) was 913.9 / 1026.8 MiB sequentially and 1034.8 / 1058.8 MiB simultaneously.

## Sequential confirmation

After the first sequential cohort included one reversal, a second cohort ran four new pairs with the same binaries, signed fixture, arm order and six workers. The pair count and order were recorded before launch. All eight processes completed, with 16 further distinct Payments verified.

Mean CPU was 303.378 / 305.520 seconds, a 0.71% increase with the candidate lower in 1/4 pairs. Mean elapsed time was 302.089 / 309.697 seconds, a 2.52% increase with the candidate lower in 2/4 pairs.

| Pair | First arm | CPU, baseline / candidate (s) | Elapsed, baseline / candidate (s) |
|---:|---|---:|---:|
| 1 | Baseline | 311.159 / 318.074 | 338.221 / 427.734 |
| 2 | Candidate | 295.040 / 314.316 | 251.478 / 312.234 |
| 3 | Candidate | 304.297 / 304.948 | 334.782 / 318.622 |
| 4 | Baseline | 303.015 / 284.742 | 283.875 / 180.196 |

Across all eight unprofiled sequential pairs, mean CPU was 334.924 / 329.277 seconds (1.69% lower, 4/8 pairs). Mean elapsed time was 395.802 / 387.360 seconds (2.13% lower, 5/8 pairs). The two sequential cohorts disagree on the direction of the full-wallet CPU change. The unprofiled runs measured process-wide CPU and cannot attribute that variation to a wallet operation.

## Primary generator-fold CPU

Four separate order-balanced six-worker pairs measured user plus system CPU inside each public generator fold and cold table preparation with the Darwin process clock. Every arm covered seven primary openings with 18 dispatches each and two cold preparations. All Rayon work for the preceding commitments and scalar folds joined before the generator timer. The clock includes any concurrent activity by the in-process memory sampler. Whole-opening CPU uses 0.5-second stage samples.

| Per wallet round trip | Baseline CPU (s) | Candidate CPU (s) | Mean saved (s) | Reduction | Candidate lower |
|---|---:|---:|---:|---:|---:|
| Primary cold preparation | 1.209 | 1.610 | -0.401 | -33.20% | 0/4 |
| Primary first fold after preparation | 7.942 | 6.747 | +1.195 | +15.05% | 4/4 |
| Primary rounds 2–18 | 13.106 | 11.717 | +1.389 | +10.60% | 4/4 |
| Primary generator folds including preparation | 22.257 | 20.073 | +2.183 | +9.81% | 4/4 |
| Whole primary opening, sampled | 37.612 | 34.468 | +3.145 | +8.36% | 4/4 |
| Secondary generator folds including preparation | 11.609 | 10.426 | +1.183 | +10.19% | 4/4 |

Primary generator CPU including both cold preparations, in pair order (baseline / candidate seconds), was 22.433 / 20.868, 23.174 / 20.013, 22.040 / 20.039, 21.380 / 19.374.

Across those same four profiled pairs the whole wallet averaged 309.760 / 300.450 sampled CPU-seconds, a 3.01% reduction. The candidate used less sampled CPU in all four.

## Implementation and verification

When retained memory permits, the first fold caches two shifted multiples of each public upper-half point, at 22 and 44 doublings. Each GLV scalar component then uses three shorter parts. This costs up to 8 MiB more for the primary basis and 4 MiB more for the secondary basis per engine. The benchmark uses the maximum tier for both installations, a combined 24 MiB increase in retained table capacity. With a device memory provider, early admission and a live headroom check choose the two-table, one-table or uncached path. Later large folds select a joint signed-digit schedule only when its estimated field cost beats the windowed schedule. Both paths scale a shared reciprocal once per affine batch.

The candidate passed 395 active Spartan tests, 210 active Pasta tests, both JavaScript fixture tests and 16 Rust artifact admission tests. Four fixed-entropy openings on Vesta (262,144 columns) and Pallas (131,072 columns) reproduced the baseline proof bytes and subsequent transcript and random-generator states, with zero and one inherited claim on each curve.

All seven compiler pipeline stages passed, including five-kind fixed-point compilation and independent profile derivation. The signed program SHA-256 was `1353a03a6fe5ba0beb5f42f563c890d42fabc56cc79d60f946ebb632290338c7`, the World manifest digest was `5941812813159dc96f1d46768a2735d263e3c595b7b505f0530610463b12693d`, and the derived public profile SHA-256 was `ee9536a428a9f187a48374fe925c21bf59891da1df9ad9ca431f4cb455682868`.

The subsequent test-compiler commit `2af9c55aad` reused the authenticated inputs from the first five stages. It produced the same 6,994,024-byte program in three consecutive written rounds (2, 3 and 4). An independent rederivation reproduced the same public profile. The later release-evidence check at `1fd363ed28` recorded the fixed point and candidate as passing, with seven separate release gates still incomplete.

The baseline release executable SHA-256 was `b15919efdace955c7819fc494a639be7febdb649c39a3bd54473d6f36918fca1` and the candidate was `f05b86215bc3e0b165ff699e04736600a47f651e34d56b93667e854fe33a53ad`. The control projects the six files changed by `83448fbeb4` back to their pre-change contents on `995d523d48`. Both builds include the merged Norito, crypto and filesystem changes and the same unused-import fix required to compile `iroha_primitives`. The candidate also carries its generated compiler-fixture provenance. Both arms used the same Rust compiler, target, features, profile and flags. Different build paths can change compiled bytes even for identical source.

To repeat a wallet arm, build the locked release library test for `experiments/kagemusha-spartan/Cargo.toml`. Set `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` to the signed portable wallet bundle directory and `RAYON_NUM_THREADS` to the worker count. Run the executable with `native::device_fixture::tests::two_wallet_round_trip_from_bundle --exact --ignored --nocapture --test-threads=1`.
