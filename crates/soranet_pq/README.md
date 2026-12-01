# soranet_pq

`soranet_pq` provides the post-quantum cryptography building blocks required by
the SoraNet handshake and relay tooling. It wraps the current ML-KEM
(FIPS 203) and ML-DSA (FIPS 204) parameter sets and exposes helpers for
deterministic HKDF derivations and hedged randomness.

## Features

- ML-KEM-512/768/1024 key generation, encapsulation, and decapsulation helpers.
- ML-DSA-44/65/87 key generation, detached signing, and verification helpers.
- HKDF derivation with protocol domain labels (`DH/es`, `KEM/1`, …).
- ChaCha20-based hedged RNG that mixes seed material with live OS entropy and
  reports whether the OS entropy draw succeeded.

## Example

```rust
use soranet_pq::{
    decapsulate_mlkem, encapsulate_mlkem, generate_mldsa_keypair_from_os,
    generate_mlkem_keypair_from_os, sign_mldsa_from_os, verify_mldsa, MlDsaSuite,
    MlKemSuite,
};

// ML-KEM handshake
let kem_keys = generate_mlkem_keypair_from_os(MlKemSuite::MlKem768).unwrap();
let (shared_a, ct) = soranet_pq::encapsulate_mlkem_from_os(
    MlKemSuite::MlKem768,
    kem_keys.public_key(),
)
.unwrap();
let shared_b = decapsulate_mlkem(MlKemSuite::MlKem768, kem_keys.secret_key(), ct.as_bytes()).unwrap();
assert_eq!(shared_a.as_bytes(), shared_b.as_bytes());

// ML-DSA signatures
let dsa_keys = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65)
    .expect("ML-DSA keypair generation should succeed");
let message = b"taikai-circuit";
let sig = sign_mldsa_from_os(MlDsaSuite::MlDsa65, dsa_keys.secret_key(), b"", message).unwrap();
verify_mldsa(MlDsaSuite::MlDsa65, dsa_keys.public_key(), b"", message, sig.as_bytes()).unwrap();
```

## Compact ML-DSA private-key storage

When provisioning a new key, a keystore can retain the 32-byte FIPS 204 seed
and record the selected suite alongside it. At load time, expand the seed once
and reuse the expanded key for signing. This saves 2,528, 4,000 or 4,864 bytes
of raw private-key storage for ML-DSA-44, -65 or -87 respectively. Expansion
is one-way, so an existing expanded key requires its original seed to use this
storage form. [RFC 9881 §8.1](https://www.rfc-editor.org/rfc/rfc9881.html#section-8.1)

```rust
use soranet_pq::{
    MlDsaSuite, generate_mldsa_fips_seed, generate_mldsa_keypair_from_fips_seed,
    hedged_chacha20_rng_from_os,
};

let suite = MlDsaSuite::MlDsa65;
let mut rng = hedged_chacha20_rng_from_os(b"soranet-pq:mldsa:keypair").unwrap();
let seed = generate_mldsa_fips_seed(suite, &mut rng).unwrap();
// Save seed.as_bytes() as private-key material with the suite ID.
// On restore, pass the stored suite and the exact 32 bytes to this function.
let keypair = generate_mldsa_keypair_from_fips_seed(suite, seed.as_bytes()).unwrap();
```

## Notes

- Secrets are wrapped in `Zeroizing` containers so memory is scrubbed on drop.
- ML-KEM validation rejects noncanonical 12-bit polynomial coefficients
  (values outside `q = 3329`) in public keys and in the secret-key private
  component, and secret-key validation applies the same check to the embedded
  public key before verifying `H(ek)`.
- ML-DSA secret-key validation reconstructs the committed public key, verifies
  the embedded `tr = H(pk)` value, and rejects noncanonical or internally
  inconsistent secret material before signing draws randomness.
- SoraNet ML-KEM and ML-DSA entry points require explicit hedged RNG objects or
  the fallible `_from_os` convenience helpers.
- SoraNet ML-DSA key generation, secret-key recovery, signing and verification
  share the FIPS 204 polynomial arithmetic. Tests compare the Arm NEON
  transforms coefficient by coefficient with the portable implementation and
  check verification against RustCrypto `ml-dsa` and published NIST vectors. RustCrypto `ml-kem`
  supplies key generation, encapsulation and decapsulation.
- `verify_mldsa65_detached` accepts borrowed signature/public-key bytes.
  `sign_mldsa65_detached` validates canonical secret-key bytes and returns a
  fallible signature using empty FIPS context and direct OS randomness.
  SoraNet's explicit hedged RNG APIs remain separate.

## ML-DSA arithmetic and benchmarks

Key generation and public-key recovery derive each matrix polynomial from
`rho` immediately before multiplying it. Signing expands the matrix once and
reuses it across rejection-sampling attempts. Each output coefficient is a dot
product of at most seven terms. Accumulating the products in a signed 64-bit
word allows one Montgomery reduction per coefficient. This choice follows the
use-dependent time and memory trade-off studied for Dilithium.
[Takahashi et al., 2026](https://doi.org/10.1587/transinf.2025ICP0007)

Run `cargo bench -p soranet_pq --bench mldsa` for key generation, public-key
recovery, signing, verification, and rejection of an incorrectly encoded hint.
Each timing is the median of seven passes over 64 fixed inputs. Signing includes
strict secret-key validation and exercises the same rejection attempts across
runs.

### Valid signature verification

`verify_mldsa` expands each public matrix polynomial as it accumulates
the row product. It recovers the commitment one row at a time from
`A·NTT(z) − NTT(c)·NTT(2^d t1)`, applies the signature's sparse hints, and
checks the challenge hash. The one-shot verifier uses fixed-size buffers.
[FIPS 204, Algorithm 8](https://doi.org/10.6028/NIST.FIPS.204)

With the default `simd` feature on AArch64 CPUs with SHA3 instructions,
the one-shot verifier computes two independent Keccak states per kernel call.
One lane can absorb a 136-byte SHAKE256 block of the public key or the
commitment transcript while the other squeezes a 168-byte block of
`SHAKE128(rho || column || row)`. Each sponge uses its own capacity and
padding. As each pair of matrix rows finishes, the verifier packs the hinted
high bits in row order. Complete blocks of `mu || w1Encode(w1)` can then
share kernel calls with the next row pair. One matrix-product row is reused
throughout verification. Rejection sampling continues independently until
each polynomial supplies 256 accepted coefficients. [FIPS 202](https://doi.org/10.6028/NIST.FIPS.202)
and [Lee et al., two-way Keccak on Arm, §3.9.2](https://www.mdpi.com/2079-9292/15/7/1456)

For full 168-byte SHAKE blocks on little-endian Arm with NEON, the paired
sampler unpacks four 23-bit candidates per byte shuffle. If the largest of
the 56 candidates is below the modulus, it accepts the entire block.
After four full blocks at most 224 coefficients have been accepted. When
32 to 55 places remain, the sampler tests the first 32 candidates together.
If all pass, decoding resumes at byte 96 for any remaining places. A rejected
prefix is replayed from byte zero by the portable decoder, which processes
eight candidates from three 64-bit words and preserves stream order. The 10-bit
public-key fields and 18- or 20-bit response fields use fixed-width
little-endian decoding.

The verifier reduces the difference of the two products before the inverse
NTT. An integer-bound regression test checks all eight butterfly stages against
signed 32-bit limits, including the largest public inputs across the three
suites. This follows the coefficient-bound approach used to audit ML-DSA
reduction placement. [Lee, Lim and Yoon, 2026](https://eprint.iacr.org/2026/1032)

On AArch64 targets with NEON and the `simd` feature, the forward and inverse
transforms process four Montgomery products at a time. For a coefficient
`a`, a twiddle `z` and `R = 2^32`, the signed correction
`t = a·z·q⁻¹ mod R` makes the low words of `a·z` and `t·q` identical.
Subtracting their doubled high halves and halving therefore gives exactly
`(a·z − t·q)/R`, including for negative coefficients. Interleaved loads
let four independent four-point transforms complete their two shortest
butterfly stages before storing the results. The verifier also packs the
hinted commitment directly from byte-sized high bits, four 6-bit fields or
two 4-bit fields at a time. [Becker et al., Algorithm 12](https://eprint.iacr.org/2021/986)

For repeated signatures under one public key, prepare the key once and reuse
it. Preparation retains the expanded matrix, transformed public vector and
public-key hash. Its heap payload is 20,544 bytes for ML-DSA-44, 36,928 for
ML-DSA-65 and 65,600 for ML-DSA-87. SoraNet admission-token verifiers share
one prepared issuer key across clones.

```rust
use soranet_pq::{MlDsaPreparedVerifyingKey, MlDsaSuite};

fn verify_messages(
    public_key: &[u8],
    signed_messages: &[(&[u8], &[u8])],
) -> Result<(), soranet_pq::MlDsaError> {
    let key = MlDsaPreparedVerifyingKey::new(MlDsaSuite::MlDsa65, public_key)?;
    for &(message, signature) in signed_messages {
        key.verify(b"relay", message, signature)?;
    }
    Ok(())
}
```

Run `cargo bench -p soranet_pq --bench mldsa_verify` to compare the previous
RustCrypto one-shot verifier with the streamed and prepared paths. It also
compares both implementations with a prepared key and measures preparation
plus drop separately. Each timing is the median of nine passes over 64 valid
signatures on 128-byte messages with a five-byte context. The benchmark
alternates measurement order and uses per-thread CPU time on Linux and macOS.
Key generation and signing happen before timing.

Before paired matrix expansion and fixed-width decoding, three optimized
benchmark runs on an Apple M3 Max (macOS arm64, Rust 1.99.1) gave the
following median CPU microseconds per operation. Each comparison
uses the same corpus in both implementations.

| Suite | Distinct keys, previous → streamed | Repeated key, previous one-shot → prepared | Both verifiers prepared, RustCrypto → streamed implementation | Prepare and drop |
| --- | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 55.23 → 38.05 | 55.80 → 15.03 | 25.98 → 14.95 | 25.88 |
| ML-DSA-65 | 93.79 → 59.42 | 92.96 → 20.32 | 37.77 → 20.23 | 47.79 |
| ML-DSA-87 | 156.17 → 103.78 | 150.40 → 27.68 | 55.35 → 26.95 | 87.02 |

### One-shot verification with distinct keys

A second comparison loaded the saved streamed verifier and the updated
verifier into the same process on the same M3 Max. Both used the same
optimized Cargo profile and Rust version. Each of seven runs timed nine
alternating passes over the same 64 signatures per suite, changing the
public key on every verification. Suite order rotated between runs. The
columns give the median of the seven per-run median CPU times, in
microseconds per signature. Speedup is their ratio. Every suite was faster
in each of the seven runs with paired SHA3 enabled.

| Suite | Earlier reported | Streamed, remeasured | Updated | Speedup |
| --- | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 38.05 | 37.07 | 25.27 | 1.47× |
| ML-DSA-65 | 59.42 | 59.08 | 37.41 | 1.58× |
| ML-DSA-87 | 103.78 | 96.10 | 57.29 | 1.68× |

A separate run with `--no-default-features --features pqc` measured the
portable matrix path on the same machine. Its median within-pass speedups
over the saved verifier were 1.09×, 1.10× and 1.10× respectively. Both
implementations receive an encoded key for every call. Key generation,
signing and corpus construction are outside the timed region.

### Distinct-key verification with four-lane transforms

On the same Apple M3 Max and Rust 1.99.1, the saved paired-SHA3 verifier
from `ec2a8a5048` and the new verifier ran against identical inputs in the
same process. The 64-key corpus, seven runs, nine alternating passes, and
thread CPU clock match the preceding comparison. Times are median CPU
microseconds per valid signature. Speedup divides the remeasured previous time by the new time. Absolute
times varied between sessions on this shared host.

| Suite | Previously reported | Previous, remeasured | New | Speedup |
| --- | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 25.27 | 29.90 | 21.20 | 1.41× |
| ML-DSA-65 | 37.41 | 43.76 | 31.57 | 1.39× |
| ML-DSA-87 | 57.29 | 70.39 | 52.31 | 1.35× |

A separate `sample` run collected main-thread stacks every millisecond for
four seconds per suite and build. Sampling started after corpus construction
and one warmup pass. The share sampled directly in the forward and inverse
transforms fell from 28.6% to 14.5% for ML-DSA-44, from 28.9% to 12.3%
for ML-DSA-65 and from 25.1% to 10.2% for ML-DSA-87. The Keccak
permutation accounted for 50.9%, 50.7% and 59.1% of the new samples.

With the crate's `simd` feature disabled in both versions, median within-pass
speedups were 1.046×, 1.041× and 1.019× for ML-DSA-44, -65 and -87
respectively. Both versions in this comparison used the portable transforms
and matrix sampler. Each timing includes decoding a public key and its
signature. [Paired CPU samples for both configurations](benches/results/mldsa-distinct-m3-max.csv)

### Pairing public-key hashing with matrix expansion

SHAKE128 and SHAKE256 use the same 24-round Keccak-f[1600] permutation.
The Arm kernel evaluates `(P(s), P(t))` in a single call even when the two
states have different rates. The 64-key benchmark corpus required five
squeezes for every matrix polynomial. Sharing kernel calls between
SHAKE256(pk) and matrix expansion reduced the combined invocation counts
from 50 to 45 for ML-DSA-44, 90 to 85 for ML-DSA-65, and 160 to 150 for
ML-DSA-87. The sampler continues until each polynomial has 256 accepted
coefficients. The key and signature encodings follow FIPS 204.
[FIPS 202](https://doi.org/10.6028/NIST.FIPS.202) and [FIPS 204](https://doi.org/10.6028/NIST.FIPS.204)

The previous benchmark's saved verifier and the mixed-rate verifier ran in
the same process on the M3 Max with Rust 1.99.1. Each of seven runs timed
nine alternating passes with 64 distinct encoded public keys per pass. Suite
order rotated between runs. Times are the medians of the seven run medians,
in thread CPU microseconds per valid signature. Latency reductions use the
previous binary remeasured in the same run series. The verifier images had
SHA-256 prefixes `b7fb0272e16f3a96` (previous) and `837a8b7c9be72e77` (mixed-rate).

| Suite | Previously reported (µs) | Previous, remeasured (µs) | Mixed-rate (µs) | Latency reduction |
| --- | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 21.20 | 19.895 | 18.606 | 6.5% |
| ML-DSA-65 | 31.57 | 29.854 | 28.885 | 3.2% |
| ML-DSA-87 | 52.31 | 46.564 | 44.629 | 4.2% |

Repeating the comparison with 512 verifications per pass, cycling through the
same 64 distinct keys, gave reductions of 5.4%, 2.3% and 3.7%, respectively.
Four-second stack samples put the new Keccak permutation at 44.0%, 46.4%
and 48.7% of main-thread samples, respectively. The corresponding shares
for the saved binary in this session were 44.7%, 51.7% and 53.4%.
[Raw paired measurements for both pass lengths](benches/results/mldsa-distinct-keccak-m3-max.csv)

### Scheduling commitment hashing across row pairs

For two matrix polynomials requiring five squeezes each, let `h ≤ 10` be
the number of ready SHAKE256 blocks. Pairing `⌊h/2⌋` blocks with one
polynomial and `⌈h/2⌉` with the other gives `5 + ⌈h/2⌉` kernel calls
instead of `5 + h`. The hash blocks stay in input order. While hashing
the commitment, the verifier carries an odd block into the next row pair.
This uses the stream regrouping principle studied by Zhang et al.
[Efficient SIMD SHAKE through Cost-Aware Permutation Scheduling](https://opencryptology.org/2026/2666)

Across the 64-key corpus, all 6,528 matrix polynomials supplied at least
256 accepted coefficients in five squeezes. Kernel calls for public-key
hashing, matrix expansion and commitment hashing together fell from 52 to 51
for ML-DSA-44, 92 to 88 for ML-DSA-65, and 159 to 156 for ML-DSA-87.
The verifier also packs each product row immediately, so the reusable row
occupies 1 KiB in place of the previous 4, 6 or 8 KiB result vector.

On the Apple M3 Max (Rust 1.99.1), the previous implementation was rebuilt
from the preserved source with the same lockfile and release profile as the
candidate. The two verifier images ran in one process on the same corpus.
Their SHA-256 prefixes were `f7a0823a13cf5558` and `bfa86a2e4b2e694f`,
respectively. Each verifier first warmed up on 64 distinct encoded keys,
128-byte messages and the five-byte context `bench`. Each of seven runs
timed nine alternating passes over those keys, decoding a key on every call.
Times are medians of the seven per-run medians in
thread CPU microseconds per valid signature. Reductions use the remeasured
baseline.

| Suite | Previously reported (µs) | Previous, remeasured (µs) | Scheduled (µs) | Latency reduction |
| --- | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 18.606 | 18.751 | 17.948 | 4.3% |
| ML-DSA-65 | 28.885 | 28.788 | 26.773 | 7.0% |
| ML-DSA-87 | 44.629 | 45.494 | 42.902 | 5.7% |

At 512 calls per pass, ML-DSA-44 measured 18.791 → 19.154 µs, a 1.9%
increase by the same statistic. ML-DSA-65 and ML-DSA-87 measured 8.7%
and 1.5% lower latency. The median reduction within individual paired passes
was 2.8%, 8.0% and 2.6%, respectively. In separate four-second profiles the
Keccak permutation accounted for 37.2%, 39.6% and 41.8% of main-thread
samples in the new verifier.
[Raw paired CPU measurements](benches/results/mldsa-distinct-commitment-m3-max.csv)

A separate measurement timed windows of 512 contiguous verifications in
ABBA or BAAB order, with A denoting the baseline. It rotated the suites
over seven runs of five quartets. For each quartet the reduction was
`1 − (B₁ + B₂)/(A₁ + A₂)`. Median within-quartet reductions were 4.0%,
7.7% and 2.0%. This order balances a linear timing drift across the four
windows. [Raw 512-call quartets](benches/results/mldsa-distinct-commitment-m3-max-quartets.csv)

The sequential verifier keeps its full matrix-product vector in a separate
stack frame. A prefilled 1 MiB thread stack measured the deepest observed
write during verification, including the common harness. Across 64 distinct
valid keys per suite, the depths were 24,648 → 24,328 bytes for ML-DSA-44,
30,360 → 26,472 for ML-DSA-65 and 44,064 → 30,616 for ML-DSA-87.
These figures cover this compiler, target and input corpus.

### Scheduling the message representative

For one-shot verification on Arm SHA3, a message representative whose padded
input occupies two SHAKE256 blocks can share permutation calls with matrix
expansion. The input is `tr || 0x00 || ctx_len || ctx || message`.
With the five-byte benchmark context, messages of 64, 128 and 201 bytes
exercise one, two and three blocks respectively. The 128-byte workload takes
the new path. In a subsequent shared M3 Max run, median paired verification latency
at 128 bytes fell by 0.88%, 0.41% and 0.48% for ML-DSA-44, -65 and -87.
[Paired timing results and method](benches/results/mldsa-distinct-shared-m3-max.md)

For the 64 distinct keys and 128-byte messages in that comparison, the
scheduled verifier takes 53, 90 and 158 Keccak kernel calls for ML-DSA-44,
-65 and -87 respectively in the verification model, including the challenge.
The current row-pair layout leaves room to remove at most **one, one and
zero** more calls by changing their order. These are counts for this corpus.

To obtain the bound, count each useful permutation of one state once. The
matrix streams take five squeezes each, the challenge takes one, and the
public key, message representative and commitment take their padded SHAKE256
block counts. This gives `U = 100, 175, 312` useful permutations. Before
the last pair of rows is ready, only `64 + (K − 2) × packed_row_bytes`
commitment input bytes are available. The last `S = 4, 3, 3` commitment
blocks must therefore run in sequence after all matrix work. A two-state
kernel needs at least `S + ceil((U − S) / 2)` calls, or 52, 89 and 158.
The bound assumes one verification at a time and both rows of a pair
becoming available together. Reducing the cost of a call or decoding its
output can still reduce verification time at the bound.

### Six-round groups for the two-state Arm permutation

The experimental macOS Arm SHA3 path specializes the two-state kernel for
all 24 Keccak-f rounds. In the retained M3 Max binary, three vector copies
occur per round. Each source register is overwritten before its next read,
so the destination can take its physical register. The resulting
logical-to-physical register map per round has cycles `(3 15)(2 19 24)`.
Their lengths are two and three. The original layout therefore returns
after six rounds, and four groups use all 24 constants in order.

The retained loop executes 74 instructions per round. The proposed loop
executes 404 per six rounds, including constant loads and loop control.
This removes 160 executed instructions from the 24-round loop and adds
1,320 bytes to its static instruction footprint on AArch64. The counts
exclude both kernels’ setup and return paths. On the shared M3 Max the six-round kernel increased median paired
verification latency across all nine suite and message-length combinations.
The linked verifier grew by 48 bytes. Both images returned all 801 expected
signature verdicts, including 36 rejections.
[Timing, stack and profile results](benches/results/mldsa-distinct-shared-m3-max.md)

### Reading the challenge sampler in SHAKE256 blocks

The FIPS 204 `SampleInBall` implementation reads one 136-byte SHAKE256 rate
block, takes the first eight bytes for signs, then consumes rejection samples
in order. It refills the block on demand. The unit tests compare against a
bytewise reader for all three parameter sets and force rejections across
block boundaries. Against the two-block scheduling implementation, the shared M3 Max
comparison found changes between a 0.19% latency increase and a 0.45%
reduction across the nine suite and length combinations.
[Reproduce both distinct-key comparisons](benches/compare/README.md)

## Independent known-answer coverage

The crate retains the six pinned PQClean count-zero responses and also checks a
[50-case official NIST ACVP subset](tests/fixtures/acvp/README.md) across all
ML-KEM and ML-DSA parameter sets. Tests compare independently published outputs,
strict key checks, implicit rejection, signature rejection and context/message
binding. The subset's source revision, full-source hashes, selected case IDs and
reproduction command are documented with the fixtures. This bounded coverage
does not claim ACVP certification or cross-platform qualification.

## C FFI

Workspace builds emit the Rust library. Build the C-compatible artifacts
explicitly with Cargo's crate-type override; Rust does not support conditional
crate types in source attributes.
A ready-to-use header lives at `crates/soranet_pq/include/soranet_pq.h` and
mirrors the exported symbols in `src/ffi.rs`:

```bash
# Build the release C artifacts and copy the header for your project
cargo rustc -p soranet_pq --release --lib \
  --crate-type=rlib,cdylib,staticlib
cp crates/soranet_pq/include/soranet_pq.h /path/to/project/include/
```

Developers that have [`cbindgen`](https://github.com/mozilla/cbindgen) installed
can regenerate the header after editing the FFI surface:

```bash
cbindgen --config crates/soranet_pq/cbindgen.toml \
         --crate soranet_pq \
         --output crates/soranet_pq/include/soranet_pq.h
```

The generated header exposes the `soranet_mlkem_*` and `soranet_mldsa_*` entry
points alongside the shared error codes used throughout the C ABI. Buffer
lengths use `size_t` on every platform. Writable buffers and scalar outputs
must be disjoint from the other live ranges passed to the same call; overlap is
rejected with `SORANET_PQ_ERR_BUFFER_OVERLAP` before any pointer is
dereferenced.
