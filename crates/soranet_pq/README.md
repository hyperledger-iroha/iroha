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
  share the portable FIPS 204 polynomial arithmetic. Tests check verification
  against RustCrypto `ml-dsa` and published NIST vectors. RustCrypto `ml-kem`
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
the verifier expands two adjacent rows in parallel. All three parameter sets
have an even row count, so every matrix entry gets a partner, including the
last column of ML-DSA-65 and ML-DSA-87. Each lane independently samples
256 coefficients from `SHAKE128(rho || column || row)`. The two row
accumulators and two matrix polynomials occupy 6 KiB of temporary storage
in total. They are reused for the next row pair. This applies two-way Keccak
to independent entries within a single public key.
[Parallel hashing on Arm, §3.9.2 (2026)](https://www.mdpi.com/2079-9292/15/7/1456)

Both the paired and portable paths decode eight 23-bit rejection-sampling
candidates from three 64-bit words. A group whose candidates are all below
the modulus can be copied in full. If any candidate is rejected or fewer
than eight coefficients are needed, the verifier consumes the accepted
values in order. The 10-bit public-key fields and the 18- or 20-bit response
fields also use fixed-width little-endian decoding.

The verifier reduces the difference of the two products before the inverse
NTT. An integer-bound regression test checks all eight butterfly stages against
signed 32-bit limits, including the largest public inputs across the three
suites. This follows the coefficient-bound approach used to audit ML-DSA
reduction placement. [Lee, Lim and Yoon, 2026](https://eprint.iacr.org/2026/1032)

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
