# Two-of-four threshold BLS combination

This benchmark measures `AdaptiveThresholdBlsPublicTranscript::combine_partial_signatures` for the six pairs of a four-seat beacon committee. It compares the implementation at `23efb15b9f5effa7d0705fdd11fdc0b341a263aa` with the two-point interpolator and joint proof-equation verifier.

| Signer seats | Baseline CPU (ms) | Optimized CPU (ms) | Paired CPU reduction |
| --- | ---: | ---: | ---: |
| 1, 2 | 5.806 | 4.904 | 15.2% |
| 1, 3 | 5.524 | 4.940 | 11.6% |
| 1, 4 | 5.675 | 4.975 | 13.2% |
| 2, 3 | 5.696 | 4.737 | 17.3% |
| 2, 4 | 5.725 | 4.688 | 18.1% |
| 3, 4 | 5.726 | 4.714 | 16.7% |
| All four (control) | 9.416 | 8.519 | 12.0% |

Both implementations ran in one binary on an Apple M4 Max with Rust 1.99.1, optimization level 3, one codegen unit and identical dependencies. They used the same deterministic four-seat Parliament fixture and 128-byte payload. Timing included the individual share proofs, interpolation, final pairing and a byte-for-byte result check. Key generation and share signing ran before timing.

Each row summarizes 32 paired samples with alternating baseline/optimized order. Each sample averages seven combinations per implementation for a signer pair, or four combinations for the control. The time columns are medians. The reduction is the median of `1 - optimized / baseline` computed within each pair. The host was under load, so the table reports thread CPU time. The raw measurements also include wall time. [Paired samples](paired.tsv)

Run the six Criterion cases for the current checkout with the following command. The benchmark filter is `threshold_bls_two_of_four`. [Benchmark source](../../../crates/iroha_crypto/benches/parliament_crypto.rs)

```sh
cargo iroha-fast -- bench --locked -p iroha_crypto --no-default-features --features bls \
  --bench parliament_crypto -- threshold_bls_two_of_four
```

For a two-checkout Criterion comparison, copy the linked benchmark source into the baseline checkout at the same path and run the command in each checkout. Criterion reports wall time. The paired CPU measurements above used the fixture with SHA-256 digest `913f60874cb5ecc0275f576a3eb8f775dd52b55cb7b10fd40d1d89a2be9b33fe` over the committee size, threshold, transcript hash, session ID, payload and four signed shares in seat order.
