# Full wallet timings for Pasta arithmetic and matrix compilation

## Five-kind wallet with the quartic fold mask

Baseline `fec44e3179` includes the quartic fold mask. Candidate `ee97f0029e` reduces multiplication and conversion work in the Pasta fields used by generator folds and reuses complete matrix prefix products in the wallet circuit compiler. Both executables installed the same five-kind program bundle, SHA-256 `1353a03a6fe5ba0beb5f42f563c890d42fabc56cc79d60f946ebb632290338c7`, selected by the portable fixture World’s manifest digest `5941812813159dc96f1d46768a2735d263e3c595b7b505f0530610463b12693d`.

Each of the 16 timed processes installed two independent wallet engines, bootstrapped both wallets, loaded 100 into the first wallet, and transferred 10 out and back. The seven operations ended with balances of 100 and 0. Each recipient independently verified its previously unseen 10,231-byte Payment.

Four matched pairs ran sequentially with six workers. Four further pairs ran simultaneously with three workers per process on the same Apple M4 Max. Elapsed time runs from the first installation through the final Receive. Process CPU sums user and system time from launch to exit. Positive savings indicate a faster candidate.

| Comparison | Metric | Baseline mean (s) | Candidate mean (s) | Saved (s and %) | Candidate lower |
|---|---|---:|---:|---:|---:|
| Sequential | Elapsed | 54.050 | 50.615 | +3.435 (+6.36%) | 3/4 |
| Sequential | Process CPU | 203.942 | 193.817 | +10.125 (+4.96%) | 3/4 |
| Simultaneous | Elapsed | 94.496 | 91.739 | +2.758 (+2.92%) | 4/4 |
| Simultaneous | Process CPU | 216.884 | 210.198 | +6.686 (+3.08%) | 4/4 |

Each pair below shows baseline / candidate seconds. Overlap is the share of the longer process lifetime during which both simultaneous arms ran.

| Pair | First arm | Sequential elapsed | Sequential CPU | Simultaneous elapsed | Simultaneous CPU | Overlap |
|---:|---|---:|---:|---:|---:|---:|
| 1 | Baseline | 76.835 / 44.554 | 265.221 / 175.616 | 86.541 / 84.358 | 209.537 / 203.783 | 97.48% |
| 2 | Candidate | 46.342 / 44.520 | 183.018 / 177.676 | 75.430 / 73.061 | 187.508 / 181.948 | 96.86% |
| 3 | Candidate | 46.066 / 44.814 | 182.506 / 178.940 | 92.035 / 88.072 | 214.985 / 206.806 | 95.69% |
| 4 | Baseline | 46.957 / 68.571 | 185.021 / 243.035 | 123.978 / 121.463 | 255.506 / 248.255 | 97.98% |

The shared-host sequential results varied most in pairs 1 and 4. The candidate finished 32.281 s sooner in pair 1 and 21.614 s later in pair 4. Across all four pairs, the median paired saving was 1.537 s elapsed and 4.454 CPU-seconds. The simultaneous comparison saved elapsed time and CPU in every pair.

The seven operation finalizations together averaged 46.499 / 43.453 s sequentially and 83.143 / 80.570 s simultaneously. They accounted for 3.046 s and 2.573 s of the respective full-wallet savings. These timers include both the primary proof opening and wallet circuit compilation. The generator-fold breakdown below comes from separate profiles on the unmasked five-kind fixture.

| Release | Source commit | Executable SHA-256 |
|---|---|---|
| Baseline | `fec44e31793af5c2618001e9d63d10759247fc5a` | `cafb5511e2d8895c20e8e6d3ee3b53f541b1cccfe4e3dbe9cc0e5099d6d26674` |
| Candidate | `ee97f0029e94e701ebac9e10c94c4c7b41e97143` | `1be0144dbaf978eba783c0a0751e5341ff5dd13ba1d9506beb19334244a5f29d` |

The two release executables matched the qualified wallet executables byte for byte. The candidate’s corresponding preview passed 392 active wallet tests and 206 active Pasta tests. Both release executables also passed the untimed two-wallet check on this fixture.

On the exact candidate commit, the independent rerun compiled the four-kind fixed point, issued the software fixture, ran the wallet, exported the compiler originals, prepared ArchiveSent seeds, compiled the five-kind fixed point and independently derived its public profile. All seven stages passed. The rerun confirmed eight four-kind program pins and ten five-kind pins. Five-kind rounds two and three produced the same 6,994,024-byte program bundle as the landed source. The independent profile SHA-256 was `ee9536a428a9f187a48374fe925c21bf59891da1df9ad9ca431f4cb455682868`.

## Unmasked five-kind wallet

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

### Where the wallet spent its time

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

### Fixed-input opening checks

Two further pairs used the same generator bases, witness, challenges and blinding stream for each revision. Both processes independently verified all four full-width openings in both orders. Every emitted proof, next transcript challenge and next blinding scalar matched its archived bytes. Each cold run prepared its table and opened without an inherited claim. The warm run reused the table and included one inherited claim.

| Curve and inputs | Mean elapsed, baseline / candidate | Mean process CPU, baseline / candidate |
|---|---:|---:|
| Vesta, 262,144 columns, cold | 5.256 / 4.936 s | 6.638 / 6.664 s |
| Vesta, 262,144 columns, warm | 4.623 / 6.093 s | 6.077 / 5.983 s |
| Pallas, 131,072 columns, cold | 3.363 / 3.626 s | 3.528 / 3.625 s |
| Pallas, 131,072 columns, warm | 2.689 / 3.654 s | 3.129 / 3.179 s |

The fixed-input Vesta opening used 1.55% less CPU warm and 0.39% more CPU cold. The seven-opening wallet profiles used fresh proof randomness and shared-host scheduling. The eight unprofiled unmasked pairs give the full-wallet estimate for this fixture.

### Field arithmetic alone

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
