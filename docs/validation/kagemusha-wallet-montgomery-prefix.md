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

To reproduce one wallet arm, check out the desired revision, set `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` to the signed bundle directory, and run this command from the Iroha root. For timing, build once and invoke the resulting release test executable in a fresh process for each arm.

```sh
RAYON_NUM_THREADS=6 cargo test --manifest-path experiments/kagemusha-spartan/Cargo.toml \
  --locked --offline --release --lib native::device_fixture::tests::two_wallet_round_trip_from_bundle \
  -- --exact --ignored --nocapture --test-threads=1
```
