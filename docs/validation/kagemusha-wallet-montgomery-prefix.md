# Full wallet timings for Pasta arithmetic and matrix compilation

Baseline `e695f090d1` and the signed performance candidate `318a16dca4` ran the same unmasked signed 968f bundle on a shared Apple M4 Max. Each fresh process installed two independent wallet engines, bootstrapped both, loaded 100, sent 10 out and back, verified both previously unseen 10,231-byte Payments and finished with balances of 100 and 0.

The candidate includes two changes. In `a7f1e81601`, dense Montgomery multiplication derives the cancelled low word’s carry from its nonzero bit. The square keeps its direct multiply-add carry. An ordinary 64-bit word enters Montgomery form as −4 times the modulus offset times the word, and a canonical residue leaves Montgomery form in one reduction. In `318a16dca4`, the matrix compiler looks up a complete prefix product by its bit positions and values. A cache miss creates missing products in the original high-to-low instruction order. Each wallet proof still checks its compiled matrix against the authenticated program.

Four pairs per comparison ran in baseline-first, candidate-first, candidate-first, baseline-first order. The sequential comparison used six workers. The simultaneous comparison used three per process. Elapsed time starts at the first independent installation and ends at final Receive. Process CPU includes user and system time. Positive savings indicate a faster candidate.

| Full wallet | Mean elapsed in seconds, baseline / candidate | Elapsed saved | Mean process CPU in seconds, baseline / candidate | CPU saved |
|---|---:|---:|---:|---:|
| Sequential | 109.502 / 95.701 | +13.802 s (+12.60%, 3/4) | 243.493 / 227.470 | +16.022 s (+6.58%, 4/4) |
| Simultaneous | 201.128 / 196.459 | +4.669 s (+2.32%, 4/4) | 246.076 / 238.204 | +7.872 s (+3.20%, 4/4) |

| Pair | Sequential elapsed (s) | Sequential CPU (s) | Simultaneous elapsed (s) | Simultaneous CPU (s) |
|---:|---:|---:|---:|---:|
| 1 | 99.520 / 90.177 | 238.986 / 220.223 | 217.892 / 214.311 | 249.027 / 240.957 |
| 2 | 129.366 / 95.607 | 237.930 / 230.435 | 202.924 / 196.607 | 258.330 / 250.494 |
| 3 | 108.076 / 93.468 | 249.368 / 226.345 | 241.797 / 237.873 | 242.688 / 234.803 |
| 4 | 101.048 / 103.551 | 247.687 / 232.879 | 141.899 / 137.044 | 234.259 / 226.563 |

All 206 Pasta tests, 384 active wallet tests and four signed-original checks passed. All four simultaneous pairs overlapped for at least 96.6% of the longer process.

Release executable SHA-256 fingerprints were `627dd4cd6d776556e5e8bff31515852429b5f627c8c34071447eb46065a9a44e` and `0c7c59a1b66ef2a3abbec18bc43e851d7eca5b56a76a40b205acc143bab6aa7b`.

Sequential pair 2 contributed 33.759 s of the 55.207 s total elapsed saving across four pairs. Pair 4 took 2.503 s longer and used 14.808 fewer CPU-seconds. Mean one-minute host load during the eight sequential arms ranged from 625 to 965 on 16 logical CPUs. Mean sequential peak RSS was 1107.8 / 1120.9 MiB.

A separate dense-multiplication trial timed ordinary folds of 16,384 generators for six recorded wallet challenges. Each cell aggregates six order-balanced pairs. CPU time fell 4.85% and 3.56% for Vesta with three and six workers respectively, and 0.96% and 4.20% for Pallas. These reduced-size folds isolate the arithmetic change. The wallet table measures the combined candidate.

## Where the wallet spent its time

Two additional six-worker wallet pairs ran in opposite orders with profiling enabled. Each process made seven primary Vesta openings and seven secondary Pallas openings. Values below are mean totals per wallet round trip. The opening CPU column comes from OS sampling. The nested generator-fold timers measure elapsed time and include two cold table preparations where indicated.

| Profiled stage | Baseline | Candidate | Saving |
|---|---:|---:|---:|
| Primary opening, elapsed | 23.825 s | 16.670 s | 7.155 s (30.03%) |
| Primary opening, sampled CPU | 46.080 s | 44.215 s | 1.865 s (4.05%) |
| Primary generator folds, including preparation | 11.436 s | 7.625 s | 3.811 s (33.33%) |
| Primary generator folds after round one | 8.126 s | 4.826 s | 3.300 s (40.61%) |
| Secondary opening, elapsed | 11.165 s | 9.710 s | 1.455 s (13.03%) |
| Secondary opening, sampled CPU | 21.345 s | 20.560 s | 0.785 s (3.68%) |
| Primary matrix compilation, elapsed | 13.465 s | 8.610 s | 4.855 s (36.06%) |
| Secondary matrix compilation, elapsed | 0.700 s | 0.530 s | 0.170 s (24.29%) |

Primary opening CPU was 48.34 / 44.71 s in the first pair and 43.82 / 43.72 s in the reversed pair. All 14 matrix compilations per process had identical instruction, shared-operation, constant-pool and prefix-product counts across their matched arms. The largest primary prefix memo allocation across those compilations grew from 11,698,176 to 12,242,368 bytes. Across the unprofiled wallet pairs, the seven finalization steps together accounted for 12.913 s of sequential and 4.645 s of simultaneous mean elapsed savings.

## Fixed-input opening checks

Two further pairs used the same generator bases, witness, challenges and blinding stream for each revision. Both processes independently verified all four full-width openings in both orders. Every emitted proof, next transcript challenge and next blinding scalar matched its archived bytes. Each cold run prepared its table and opened without an inherited claim. The warm run reused the table and included one inherited claim.

| Curve and inputs | Mean elapsed, baseline / candidate | Mean process CPU, baseline / candidate |
|---|---:|---:|
| Vesta, 262,144 columns, cold | 5.256 / 4.936 s | 6.638 / 6.664 s |
| Vesta, 262,144 columns, warm | 4.623 / 6.093 s | 6.077 / 5.983 s |
| Pallas, 131,072 columns, cold | 3.363 / 3.626 s | 3.528 / 3.625 s |
| Pallas, 131,072 columns, warm | 2.689 / 3.654 s | 3.129 / 3.179 s |

The fixed-input Vesta opening used 1.55% less CPU warm and 0.39% more CPU cold. The seven-opening wallet profiles used fresh proof randomness and shared-host scheduling. Use the eight unprofiled pairs above for the full-wallet estimate.

## Field arithmetic alone

Eight new pairs compared the same baseline executable to its direct child `a7f1e81601`. This child contains only the Pasta arithmetic changes and their tests. Both arms used the original matrix compiler, signed 968f bundle, worker counts and run order. The arithmetic-only executable SHA-256 was `ceb3cf012f44274230cac889ff0770f696aede27b16af7aa653a410da572ffcd`. Its 11 arithmetic unit tests, three independent field oracle tests and four signed-original checks passed.

| Full wallet | Mean elapsed, baseline / arithmetic | Elapsed saved | Mean CPU, baseline / arithmetic | CPU saved |
|---|---:|---:|---:|---:|
| Sequential | 98.729 / 97.862 s | 0.866 s (0.88%, 3/4) | 226.812 / 222.053 s | 4.759 s (2.10%, 4/4) |
| Simultaneous | 115.408 / 112.663 s | 2.745 s (2.38%, 4/4) | 215.649 / 209.633 s | 6.015 s (2.79%, 4/4) |

| Pair | Sequential elapsed (s) | Sequential CPU (s) | Simultaneous elapsed (s) | Simultaneous CPU (s) |
|---:|---:|---:|---:|---:|
| 1 | 102.382 / 100.774 | 233.649 / 226.141 | 118.009 / 115.521 | 222.343 / 215.693 |
| 2 | 99.472 / 94.056 | 225.308 / 219.211 | 118.998 / 116.114 | 224.375 / 218.213 |
| 3 | 97.660 / 102.673 | 224.529 / 219.801 | 116.269 / 113.693 | 213.858 / 207.378 |
| 4 | 95.400 / 93.946 | 223.763 / 223.059 | 108.355 / 105.322 | 202.018 / 197.250 |

Each simultaneous pair overlapped for at least 97.19% of the longer process. The field arithmetic serves generator folds and other wallet operations. The two sets of pairs ran at different times on the shared host. For example, the same simultaneous baseline averaged 201.128 s in the combined comparison and 115.408 s here. Each saving uses its own matched baseline.

Regenerating the candidate's Kotodama compiler fixture changed only its source-closure SHA-256. The compiled contract bytes and metadata matched, both JavaScript fixture tests passed, and all 16 Rust artifact-admission tests passed. The signed fixture commit on the candidate branch is `6561d3456f`.

## Four-kind wallet with the quartic fold mask

A separate comparison used the four-kind software-signed fixture issued by fold-mask candidate `0fa1fcd6a3`, program bundle SHA-256 `3c2c14cabd73d507976ada41ad6dec2944d3f7c49c5d8a76a140888f1e995403`. Both revisions included the quartic mask and the two lockfile updates required by the current `iroha_crypto` dependencies. Baseline `319a3b63af` used the original arithmetic and matrix compiler. Candidate `87901b311e` added the same four source-file changes as `318a16dca4`.

All 16 fresh processes completed the two installations, seven wallet operations and two independent verifications. Every Payment was 10,295 bytes. Process overlap ranged from 96.32% to 97.34% in the simultaneous pairs. On the combined candidate, 392 active masked wallet tests and 206 Pasta tests passed.

| Full wallet | Mean elapsed, baseline / candidate | Elapsed saved | Mean CPU, baseline / candidate | CPU saved |
|---|---:|---:|---:|---:|
| Sequential | 78.932 / 76.833 s | 2.099 s (2.66%, 3/4) | 252.494 / 241.109 s | 11.385 s (4.51%, 4/4) |
| Simultaneous | 113.818 / 110.292 s | 3.527 s (3.10%, 4/4) | 239.266 / 231.851 s | 7.414 s (3.10%, 4/4) |

| Pair | Sequential elapsed (s) | Sequential CPU (s) | Simultaneous elapsed (s) | Simultaneous CPU (s) |
|---:|---:|---:|---:|---:|
| 1 | 80.585 / 77.723 | 248.902 / 240.421 | 109.123 / 105.686 | 240.693 / 232.396 |
| 2 | 81.999 / 76.493 | 255.203 / 243.419 | 117.517 / 114.394 | 240.218 / 232.571 |
| 3 | 78.603 / 83.419 | 255.469 / 246.447 | 117.768 / 114.299 | 242.037 / 235.264 |
| 4 | 74.542 / 69.698 | 250.401 / 234.150 | 110.865 / 106.788 | 234.114 / 227.175 |

## Reproduction

To reproduce one wallet arm, check out the desired revision, set `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` to the signed bundle directory, and run this command from the Iroha root. For timing, build once and invoke the resulting release test executable in a fresh process for each arm.

```sh
RAYON_NUM_THREADS=6 cargo test --manifest-path experiments/kagemusha-spartan/Cargo.toml \
  --locked --offline --release --lib native::device_fixture::tests::two_wallet_round_trip_from_bundle \
  -- --exact --ignored --nocapture --test-threads=1
```
