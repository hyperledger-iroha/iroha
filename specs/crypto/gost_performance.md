# GOST Performance Workflow

This note documents how we track and enforce the performance envelope for the
GOST signing backend (CryptoPro 256-bit A/B/C and RFC 7836 512-bit A/B).

## Running locally

```bash
make gost-bench                     # run benches + tolerance check
make gost-bench GOST_BENCH_ARGS="--tolerance 0.30"  # override guard
make gost-dudect                    # run the constant-time timing guard
./scripts/update_gost_baseline.sh   # bench + rebaseline helper
```

The `scripts/gost_bench.sh` script runs the combined benchmark in three steps.

1. Executes `cargo bench -p iroha_crypto --bench gost_sign --features gost -- sign_verify/sign_verify/ --noplot`.
2. Runs `gost_perf_check` against `target/criterion`, verifying medians against the
   checked-in baseline (`crates/iroha_crypto/benches/gost_perf_baseline.json`).
3. Injects the Markdown summary into `$GITHUB_STEP_SUMMARY` when available.

The same harness can time signing and verification separately. The verification case reuses a signature prepared before the timed loop. To measure all five GOST curves for one operation, run either command.

```bash
cargo bench -p iroha_crypto --bench gost_sign --features gost -- 'sign_verify/sign/gost' --noplot
cargo bench -p iroha_crypto --bench gost_sign --features gost -- 'sign_verify/verify/gost' --noplot
```

Use `sign_verify/verify/gost512` as the Criterion filter to time the two 512-bit sets separately. For comparisons of the signed-digit scan, reuse the same public keys, messages and signatures on both revisions. Digit weights vary with the input. Include valid keys equal to the generator and its negative when measuring stack use, since they exercise the tangent and inverse-point cases.

To refresh the baseline after approving a regression/improvement, run:

```bash
make gost-bench-update
```

or directly:

```bash
./scripts/gost_bench.sh --write-baseline \
  --baseline crates/iroha_crypto/benches/gost_perf_baseline.json
```

`scripts/update_gost_baseline.sh` runs the bench + checker, overwrites the baseline JSON, and prints
the new medians. Always commit the updated JSON alongside the decision record in
`crates/iroha_crypto/docs/gost_backend.md`.

### Current reference medians

| Algorithm            | Median (µs) |
|----------------------|-------------|
| ed25519              | 69.67       |
| gost256_paramset_a   | 1136.96     |
| gost256_paramset_b   | 1129.05     |
| gost256_paramset_c   | 1133.25     |
| gost512_paramset_a   | 8944.39     |
| gost512_paramset_b   | 8963.60     |
| secp256k1            | 160.53      |

## CI

`.github/workflows/gost-perf.yml` uses the same script and also runs the dudect timing guard.
CI fails when the measured median exceeds the baseline by more than the configured tolerance
(20% by default) or when the timing guard detects a leak, so regressions are caught automatically.

## Summary output

`gost_perf_check` prints the comparison table locally and appends the same content to
`$GITHUB_STEP_SUMMARY`, so CI job logs and run summaries share the same numbers.
