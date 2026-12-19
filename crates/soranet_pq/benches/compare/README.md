# Distinct-key ML-DSA image comparison

Build each revision of `soranet_pq` in its own Git checkout with the same host Rust toolchain. The driver loads both verifier images into one process and calls the public one-shot API with an encoded key on every verification. macOS and Linux hosts need Rustup, a C compiler and Python 3.9 or later.

From the checkout containing this harness, use separate, new output directories. For the original M3 Max measurements use Rust 1.99.1. The first command also generates the public corpus before any timing. Its 12 SHA-256 digests must match the saved inputs for all 576 signatures.

```sh
bench=crates/soranet_pq/benches/compare/compare.py
python3 "$bench" image /path/to/control   /tmp/mldsa-control   --toolchain 1.99.1 --prepare
python3 "$bench" image /path/to/candidate /tmp/mldsa-candidate --toolchain 1.99.1
python3 "$bench" measure /tmp/mldsa-control /tmp/mldsa-candidate /tmp/mldsa-results
```

To isolate the two Keccak changes, compare retained revision `a6132f302d` with scheduling revision `2a05813aef`. For the second comparison keep the scheduling image, build buffered-sampler revision `3e8ae58229`, and use the same prepared driver and corpus.

```sh
python3 "$bench" image /path/to/buffered /tmp/mldsa-buffered --toolchain 1.99.1
python3 "$bench" measure /tmp/mldsa-candidate /tmp/mldsa-buffered /tmp/mldsa-buffered-results \
  --driver-from /tmp/mldsa-control
```

For the 32-coefficient NEON tail, build its parent as the control and the
tail commit as the candidate. Measure the pair using the same prepared driver
and corpus. This isolates the decoder from both earlier Keccak changes and
from changes in other crates. The tail path requires little-endian AArch64
with NEON, the `simd` feature and the paired SHA3 verifier.

Run timing on an otherwise idle host. Each of seven runs rotates the three parameter sets. For each of the 64-, 128-, and 201-byte messages, `quartets.csv` records five alternating ABBA/BAAB quartets per suite, with 512 valid verifications cycling over 64 keys in each window. The reduction for each quartet is one minus the sum of candidate times divided by the sum of control times. The summary reports the median of the 35 paired reductions per size and suite. Times are thread CPU microseconds per verification.

The separate `paired.csv` reproduces the historical 128-byte, 64-key comparison with nine alternating paired passes per suite and run. Its reported control and candidate times are the medians of seven within-run medians. `measurement.json` identifies both repository revisions, dirty paths, lockfile and image hashes, compiler settings, toolchain and measurement host. `summary.json` accompanies both CSVs. Use the image hashes to distinguish newly built controls from binaries retained during earlier measurements.
