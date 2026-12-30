# Masked five-kind wallet proof opening

Baseline `fb1beb066ea390c54896e0bd9f489dd375ba55bf` and candidate `0df67a6a01d238637f254280a3cf504860107792` ran the same signed five-kind wallet program with the quartic fold mask. Each fresh process installed two independent engines, bootstrapped both wallets, loaded 100, sent 10 out and back, and finished with balances of 100 and 0. Each recipient verified a previously unseen 10,231-byte Payment.

The prover factors public column weights across high and low bits. This removes an 8 MiB equality table from each primary opening and a 4 MiB table from each secondary opening. For an inherited claim, it adds the weighted tensor to the private opening vector by rows and computes the public inner product from the same factored relation used by the verifier. A single parallel pass folds the private and public scalar vectors in each round. Slot weights advance by multiplication, and quadratic interpolation uses a shared half-product. Complete Pasta point operations multiply by the curve coefficients 8 and 15 with a single word reduction.

## End-to-end measurements

Four matched pairs used six Rayon workers with one wallet process at a time. Four further pairs ran both processes together with three workers each. Elapsed time starts at the first installation and ends at final Receive. Process CPU includes user and system time from launch through exit. A positive saving is a faster candidate. The 16 timed processes verified 32 distinct Payments. Measurements were taken on a shared Apple M4 Max with profiling disabled.

| Comparison | Metric | Baseline mean (s) | Candidate mean (s) | Mean saved (s) | Change | Candidate lower |
|---|---|---:|---:|---:|---:|---:|
| Sequential | Elapsed | 48.3865 | 44.9470 | +3.4395 | +7.11% | 4/4 |
| Sequential | Process CPU | 190.0315 | 178.0627 | +11.9688 | +6.30% | 4/4 |
| Simultaneous | Elapsed | 84.6893 | 84.0958 | +0.5935 | +0.70% | 4/4 |
| Simultaneous | Process CPU | 201.9214 | 200.1720 | +1.7494 | +0.87% | 4/4 |

Each cell gives baseline / candidate seconds. Overlap is the fraction of the longer process lifetime shared by the two simultaneous arms.

| Pair | First arm | Sequential elapsed | Sequential CPU | Simultaneous elapsed | Simultaneous CPU | Overlap |
|---:|---|---:|---:|---:|---:|---:|
| 1 | Baseline | 43.507 / 43.054 | 172.385 / 171.402 | 80.170 / 79.554 | 196.655 / 194.800 | 99.23% |
| 2 | Candidate | 46.846 / 44.502 | 187.365 / 177.455 | 80.505 / 79.742 | 196.543 / 194.565 | 99.05% |
| 3 | Candidate | 53.274 / 45.232 | 203.548 / 180.024 | 77.285 / 76.757 | 192.865 / 191.074 | 99.31% |
| 4 | Baseline | 49.919 / 47.000 | 196.829 / 183.370 | 100.797 / 100.330 | 221.624 / 220.248 | 99.54% |

Median paired sequential savings were +2.631 elapsed seconds and +11.685 process CPU-seconds.

Across the seven wallet operations, finalization averaged 41.364 / 38.456 elapsed seconds sequentially and 74.324 / 73.687 simultaneously.

## Primary opening profile

Two contiguous six-worker pairs ran in candidate-first and baseline-first order, with seven primary Vesta openings and seven secondary Pallas openings per process. Stage CPU is estimated from Darwin process and thread polls at a target interval of 0.5 s. The nested IPA timers record elapsed time and include periods when the process was descheduled. Each process prepared two cold bases per curve.

| Profiled total per round trip | Baseline mean (s) | Candidate mean (s) | Saved (s) | Candidate lower |
|---|---:|---:|---:|---:|
| Primary opening, sampled CPU | 19.495 | 19.275 | +0.220 | 1/2 |
| Primary opening, elapsed | 4.225 | 4.140 | +0.085 | 1/2 |
| Primary L/R commitments, elapsed | 1.857 | 1.797 | +0.060 | 1/2 |
| Primary generator folds with preparation, elapsed | 2.301 | 2.304 | -0.003 | 1/2 |
| Primary generator folds after round one, elapsed | 1.383 | 1.357 | +0.026 | 1/2 |
| Primary scalar folds, elapsed | 0.029 | 0.018 | +0.010 | 1/2 |
| Secondary opening, sampled CPU | 8.260 | 8.380 | -0.120 | 1/2 |

Primary sampled CPU, shown as baseline / candidate, was 19.20 / 15.64 seconds in the candidate-first pair and 19.79 / 22.91 seconds in the baseline-first pair. The two profile pairs disagree on the direction of the opening CPU change. The larger end-to-end CPU saving measures all changes together.

The initial diagnostic baseline ran before compilation under a one-minute host load of 296–733 on 16 logical CPUs. Its full wallet took 1169.091 elapsed seconds, versus 43.327 seconds in the first candidate profile after the unprofiled comparisons. Primary opening sampled CPU in those two runs was 48.67 / 16.13 seconds. The table uses the two later adjacent pairs, declared before the first candidate profile finished.

## Source and correctness

Wallet release executable SHA-256 values were `1be0144dbaf978eba783c0a0751e5341ff5dd13ba1d9506beb19334244a5f29d` for the baseline and `f1fe16d59c9df917310d0e8110fa85a500ce4808f064b775ed3b3b8bff0585ea` for the candidate. The signed program bundle SHA-256 was `1353a03a6fe5ba0beb5f42f563c890d42fabc56cc79d60f946ebb632290338c7`, selected by World manifest digest `5941812813159dc96f1d46768a2735d263e3c595b7b505f0530610463b12693d`. The baseline image was built from `ee97f0029e`. Its Cargo sources and lockfiles match `fb1beb066e`.

The candidate passed 394 active Spartan tests and 206 active Pasta tests, plus both JavaScript fixture tests and all 16 Rust artifact admission tests. Four fixed-entropy openings reproduced all baseline proof bytes and subsequent transcript and random-generator states, on Vesta with 262,144 columns and Pallas with 131,072 columns, with zero and one inherited claim each.

The exact candidate passed four-kind compilation, software fixture issuance, wallet execution, export of compiler originals, ArchiveSent seed preparation, five-kind compilation, and independent profile derivation. Five-kind rounds two and three reproduced the same program bundle. The independently derived public profile SHA-256 was `ee9536a428a9f187a48374fe925c21bf59891da1df9ad9ca431f4cb455682868`.

To repeat a wallet arm, build the locked release test executable for `experiments/kagemusha-spartan/Cargo.toml`. Set `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` to the selected signed portable wallet bundle directory and `RAYON_NUM_THREADS` to the worker count. Run the executable with `native::device_fixture::tests::two_wallet_round_trip_from_bundle --exact --ignored --nocapture --test-threads=1`.
