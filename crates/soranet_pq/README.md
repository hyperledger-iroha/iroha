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

Key generation and public-key recovery stream two rows of the public matrix
at a time. Signing expands the matrix once per call, then shares the matrix
and `NTT(s1)` between strict secret-key validation and the signing loop.
Hedged signing draws randomness only after validation. Each attempt
overwrites the same polynomial buffers, whose coefficients are zeroized
on drop. No expanded signing state is cached across calls.

On Arm with SHA3 and the `simd` feature, key generation and signing use
two SHAKE128 streams to expand entries in the same column together. All
suites have an even row count. Signing pairs consecutive SHAKE256 streams in
`ExpandMask`. Each lane squeezes exactly 576 or 640 bytes for its nonce.
An odd final mask column uses the single-stream sampler.

The portable matrix sampler decodes directly from the 21 little-endian
words of each SHAKE128 rate. Eight candidates fit in three words. A
maximum over complete groups lets the sampler accept them together.
On rejection both samplers compact the decoded prefix in place. The
portable path ORs eight differences `q − 1 − x` and uses the sign bit
to identify intact groups. On little-endian NEON, each accepted lane
`j` of four contributes `16 + 2^j` to a sum. Its low four bits select
a shuffle preserving stream order, and the upper bits give the number
of survivors. Both vectors of a group are loaded before either store,
so overlapping writes are safe. Tests compare the resulting stream
against an independent three-byte-at-a-time SHAKE reader.

Each matrix product accumulates at most seven terms in a signed 64-bit word
per frequency and uses one Montgomery reduction. For a resident matrix,
the inner loop computes a complete dot product before storing the result.
For the streamed matrix it accumulates across columns.
[Takahashi et al., 2026](https://doi.org/10.1587/transinf.2025ICP0007)

Portable packing and unpacking process the smallest group of fields that
fills a whole number of bytes. The largest group fits eight 13-bit coefficients
in 13 bytes. The mask sampler and the signature decoder share the same
18- or 20-bit unpacking operation.

The challenge polynomial has exactly `τ` signed unit coefficients. In the
negacyclic product each output is therefore a sum of `τ` signed inputs.
This bounds `c·s1` and `c·s2` by `τ·η = β`, and `c·t0` by `τ·4096`.
The inverse transform returns those products in their centered ranges.
Only ML-DSA-44 can reach the `γ2` rejection threshold for `c·t0`.
Tests bound all eight inverse stages and check the extreme products
against direct convolution. [FIPS 204, Algorithm 7](https://doi.org/10.6028/NIST.FIPS.204)

Both transforms use a compile-time table of the bit-reversed powers of
1753 in Montgomery form. Each root uses its even representative `r` in
`(−q, q)`. For `R = 2^32`, take the signed low word `k = r·q⁻¹ mod R`
and write `r = f·R + k·q`. Since `k` is even, Arm NEON can multiply by
`k/2` with a rounded doubling multiply-high to obtain
`m = floor((a·k + R/2)/R)`. The signed correction is exactly `a·k − m·R`,
so the Montgomery product is `a·f + m·q`, including at rounding ties.
The portable kernel computes the same `m` with a signed 64-bit product.
Both kernels combine two adjacent butterfly stages at a time. Tests
compare the results coefficient by coefficient against a radix-two
transform using ordinary Montgomery reduction.
[FIPS 204, §7.5](https://doi.org/10.6028/NIST.FIPS.204)

Run `cargo bench -p soranet_pq --bench mldsa` for key generation, public-key
recovery, signing, verification, and rejection of an incorrectly encoded hint.
Each timing is the median of seven passes over 64 fixed inputs. Signing includes
strict secret-key validation and exercises the same rejection attempts across
runs.

### Valid signature verification

`verify_mldsa` streams the public matrix. It recovers the commitment one row at a time from
`A·NTT(z) − NTT(c)·NTT(2^d t1)`, applies the signature's sparse hints, and
checks the challenge hash. Verification uses fixed-size scratch. Its
polynomials contain only public values, so they skip the volatile wipe
that the same types perform on drop in key generation and signing.
[FIPS 204, Algorithm 8](https://doi.org/10.6028/NIST.FIPS.204)

With the default `simd` feature on AArch64 CPUs with SHA3 instructions,
one-shot verification pairs the first public-key block with the first
challenge squeeze. A prepared key supplies `tr` directly, so the challenge
can share a call with the first message block instead.

During matrix expansion one lane can absorb a 136-byte SHAKE256 block
of the public key, message representative input or commitment while
the other squeezes a 168-byte block of
`SHAKE128(rho || column || row)`. Each sponge uses its own capacity and
padding. As each matrix row finishes, the verifier packs the hinted
high bits in row order. It waits until the final matrix row to absorb
the available blocks of `mu || w1Encode(w1)`. This keeps earlier matrix
streams independent once the key and message hashes finish. The verifier
reuses row scratch throughout. Each polynomial continues rejection
sampling independently until it has 256 accepted coefficients. [FIPS 202](https://doi.org/10.6028/NIST.FIPS.202)
and [Lee et al., two-way Keccak on Arm, §3.9.2](https://www.mdpi.com/2079-9292/15/7/1456)

For full 168-byte SHAKE blocks on little-endian Arm with NEON, the paired
sampler unpacks four 23-bit candidates per byte shuffle. With SHA3, while
both matrix entries have room for a full block, their states stay
interleaved between permutations. For three successive words `a, b, c`
of either stream, the decoder takes the first 12 bytes of `(a, b)`
and the last 12 bytes of `(b, c)`. This covers eight candidates without
writing out both full states. If the largest of the 56 candidates is
below the modulus, the sampler accepts the entire block.
After four full blocks at most 224 coefficients have been accepted. When
32 to 55 places remain in both streams, the paired sampler reads the
first 32 candidates directly from the interleaved state. If only one
more coefficient is needed after compaction, it tests word 12 directly.
Otherwise the tail reader resumes at byte 96 using just words 12–20.
An additional squeeze is still possible if those candidates run out.

The little-endian NEON decoder reads 16 public-key fields or eight response
fields at a time. Both 16-byte loads stay within the same 18- or 20-byte
group. The verifier decodes directly into the polynomial buffers.

The verifier distributes the factor `2^13` across the public vector and
the challenge. Since `6109 × 3974149 ≡ 8192 (mod 8380417)`, multiplying
their scaled transforms gives the required product at every frequency.
This also works with a prepared public vector. The first two transform
levels evaluate four coefficients directly. For the public vector, the
centered residues of `6109 × (1, ζ₁, ζ₂, ζ₃)` are
`(6109, −104439, −151502, −20497)`. Their absolute values sum to 282,547,
the minimum across nonzero scales. Negation preserves the sum and any
larger first coordinate alone exceeds it, so the test only needs to
search positive scales through 282,547.

Both the 10-bit public fields and the signed unit challenge fit their
respective four-term sums in signed 32-bit arithmetic. The remaining six
levels use ordinary Montgomery butterflies. This removes `256 × (K + 1)`
Montgomery reductions per one-shot verification, including 2,304 for
ML-DSA-87. For each frequency, the verifier subtracts the challenge product
from the unreduced matrix dot product in a signed 64-bit accumulator.
A single reduction gives the inverse NTT input with absolute value at
most 7,374,362. An integer-bound test checks all eight inverse stages
against signed 32-bit limits for all three suites. This follows the
coefficient-bound approach used to audit ML-DSA
reduction placement. [Lee, Lim and Yoon, 2026](https://eprint.iacr.org/2026/1032)

Little-endian NEON processes 16 frequencies at a time. Within each group,
let `P` transpose the 4×4 block of coefficients. For pointwise multiplication,
`P(x ⊙ y) = P(x) ⊙ P(y)`. The final forward butterflies can therefore leave
their four vectors in register order for the first inverse butterflies.
For fresh keys, the matrix and response stay in sampled order. Only the
completed dot product is transposed before subtracting the challenge
product. For prepared keys, the matrix is transposed once at setup and the
response transform produces that same order. Neither path changes the
order of coefficients presented to hint processing.

The portable verifier folds the inverse scale
`S = R²/256` into the final butterfly. For the difference `d` and final
root `T`, `REDC(REDC(d·T)·S) ≡ REDC(d·(T·R/256)) mod q`. The sum branch
uses `S` directly. This saves 128 Montgomery multiplications and a separate
scaling pass per row. Both outputs lie in `(−q, q)`. Signing keeps its
original representatives for the norm checks.

It encodes both the high bits and the hint direction in one
signed byte. For an inverse-transform coefficient `x`, let `q = 2mγ₂ + 1`
and `h = (−x · floor(2^47 / γ₂)) >> 47`. The reciprocal error is less than
one coefficient unit and moves the product toward zero. Consequently
`h ≡ −ceil((x mod q) / γ₂) mod 2m`. The low part is positive exactly when
`h` is odd. Flipping bit zero at each hint index and packing
`floor(−h/2) mod m` implements UseHint without rereading the coefficients.
Tests compare both hint values against integer division for every signed
representative in `(−q, q)`.

On NEON the last two inverse levels compute the same code directly as
`h = floor(−Bx/q) mod B`, where `B = (q − 1)/γ₂`. For a Montgomery
root `r = Rf + kq`, `R = 2³²` and `x ≡ fy mod q`, form the fixed-point
word `w ≡ ky − yr/q ≡ −Rx/q mod R`. Rounding the reciprocal and using
a rounded doubling multiply introduce less than one unit of error.
At zero the rounded product is exact.

The odd branches before scaling are `eb + od` and `ob + ed`, where
`e, o` are the ordinary roots represented by `−ζ₃, −ζ₂`. Compute
`(e + o)(b + d)/2` and `(e − o)(b − d)/2` with the scale folded in,
then add and subtract. The combined error is less than two units.
At an exact boundary it is an integer in `{−1, 0, 1}`, so adding one
unit keeps both results in the correct bin. Since `B` divides `q − 1`,
every nonzero residue lies at least `R/(Bq) > 5` units from a bin edge,
enough to tolerate both errors and the bias. This replaces 384 Montgomery
products per row with 256 fixed-point products. The verifier extracts
the code bytes from the registers holding the last butterflies.

For ML-DSA-44, `B = 88`. A signed doubling multiply-high by `44·2²⁴`
places `floor(88w/R)` in the high byte. This gives a signed code from
−44 to 43. Flipping bit zero at hint indices preserves that interval,
so only a negative result needs correction after halving `−h`.
For ML-DSA-65 and ML-DSA-87, `B = 32`. The high byte of `w` is already
`b = 8h + t`, `0 ≤ t < 8`. Flipping bit three at hint indices and packing
`floor((7 − b)/16) mod 16` implements UseHint.

`verify_mldsa_pair` checks two signatures with an empty context. Each
position has its own public key, message, response, hints and commitment.
On Arm SHA3 with `simd`, the two SHAKE256 states share permutation calls
for the key hashes, message representatives, challenge seeds and final
commitments. This also pairs the last commitment blocks after both matrices
are finished. Challenge rejection sampling refills each state independently.

Both Arm verification paths normally expand two matrix entries at a time
within one key. With an odd column count, the final column of two successive
rows is sampled together. The next row uses that entry in place. Keeping
one whole row available lets NEON accumulate its dot product and subtract
the challenge product in registers. The paired verifier reuses the row
scratch for both signatures.

On Apple silicon macOS with SHA3, independent matrix entries can
run in triples. Each round advances two states using the
vector SHA3 instructions and a third using integer rotates and Boolean
operations. The third state has independent capacity, padding and
rejection sampling. In the three-state kernel, two adjacent vector words
form a 32-byte table. Byte `j` of stream `h` in the corresponding pair of
64-bit words is at `j + (j & 8) + 8h` for `0 ≤ j < 16` and `h ∈ {0,1}`.
One table lookup selects the stream and unpacks four candidates. Indices
at least 32 zero-fill the high byte.

For short paired checks, write the column count as `L = 3a + b`.
Each row uses `a` triples. Group the final `b` columns across rows,
keeping these entries in row order at the end of the nine-polynomial
scratch buffer. Advance the start of the next row by `b` slots after
consuming each tail. This samples 12 of 16 entries in triples for
ML-DSA-44, all 30 for ML-DSA-65 and 54 of 56 for ML-DSA-87. The
remaining entries run in pairs. With five squeezes per entry, the two
matrices take 60, 100 and 190 kernel calls respectively. These are
invocations of different widths and costs.

For individual ML-DSA-44 and ML-DSA-65 checks with at most 69 message
and context bytes combined, the first public-key block shares a call
with the challenge. The remaining key and message hash takes 10 or 15
blocks. Write `L = 3 + b` and sample the last `b` columns of the first
`K/b` rows in pairs. Each pair takes five squeezes and advances the hash
by five blocks in the third lane. This covers exactly `5K/2` blocks.
The first three entries of each row overwrite slots whose previous
contents have already been consumed. ML-DSA-65 groups the six remaining
trailing entries in two triples.

Before the final row, four or five complete commitment blocks are ready.
The verifier interleaves them with the last three matrix entries, then
finishes each matrix stream independently if rejection sampling needs
more output. With five squeezes per entry and one for the challenge,
ML-DSA-44 uses 30 triple, three paired and three single calls. ML-DSA-65
uses 54 triple, five paired and two single calls. The same kernels serve
individual verification and whole checks within a batch.

For one ML-DSA-87 signature with at most 69 message and context bytes
combined, the 66-byte prefix and message fit in a single padded block.
On Apple silicon the five-state kernel interleaves two vector rounds
with each scalar round. The first pair finishes after 12 scalar rounds.
The second pair then takes its place. All five states complete 24 rounds.
Six groups of four scalar rounds share a 4 KiB frame whose alignment
lets the low 11 address bits identify the halfway point and the end.

The first call advances the first public-key block, the challenge and
columns 4–6 of row 6. Keep those three full matrix states for later.
The remaining 19 key blocks and the message block advance alongside
16 matrix entries, covering rows 0–1 and the last two columns of row 2.
Six groups of five entries finish rows 2–5 and start row 6. Eleven
polynomial slots suffice because each row is packed as soon as it is ready.

Label the columns of row 7 A–G. Four calls complete the three saved
states while advancing D and E. The seven available commitment blocks
then share calls with DEAB, CFAB, CFAG twice, CFBG twice and ABGG.
The last call ignores one copy of G. Rejection refills preserve the
coefficient order in each stream. Only the final data block and the
padding block of the commitment remain to be hashed sequentially.

For 70–1,973 combined bytes, the first and last rows each reserve four
entries for the transcript. Their remaining three entries form one
triple per row. Rows 1–3 share a triple for their seventh columns, as
do rows 4–6. This schedule keeps one complete row and at most two
future entries. Longer inputs use triples on intermediate rows once
the key and message no longer need partners.

The three-state kernel keeps three of its four spilled scalar words
in registers for the next column parity calculation. Round `r` reads a
four-word window beginning at `2r` and writes its successor beginning at
`2r + 2` after all input loads. This keeps each pair naturally aligned.
The 1,536-byte frame holds 52 scratch words and two copies of each round
constant so both vector lanes can load the same value in one instruction.
The two-state kernel loads from the same duplicated table directly.
Four rounds share one pointer advance and branch. The 512-byte alignment
lets the low nine bits of the pointer count exactly six such groups.
Each 16-coefficient NEON group of the reusable row also starts on a
64-byte boundary. On Apple silicon the ordinary verifier prefetches the
encoded ML-DSA-87 public key and signature at the start of each call.
It retains no key state between calls.

The paired verifier streams both messages directly from their borrowed
slices. The first eight words of each sponge carry its 64-byte digest into
the next input. The verifier clears all other words, absorbs the domain
prefix and message, then repeats the digest handoff for the packed high
bits. After the first message block, each challenge can advance one
excess block of the longer message. If fewer than two excess blocks remain,
the challenges share a call instead. The two matrices then take the largest
even number of remaining excess blocks they can accommodate. The common
message blocks and the commitment hashes run in pairs.

For consecutive full SHAKE256 blocks, the Arm SHA3 kernel keeps corresponding
state words in the same register across permutations. Each block contributes
17 new pairs of rate words. The eight capacity words in each state carry
through unchanged during absorption. Each permutation still processes all
25 words for 24 rounds. A sequential tail uses the low lane alone.

For a run of five full SHAKE256 blocks, the verifier can instead devote
the other lane to one matrix entry. The high lane exposes its 21 SHAKE128
rate words after each permutation. Both sponges retain their full state,
so a matrix stream can refill independently. Padding and transitions
between digests use the block-by-block schedule.

Let `T₁` and `T₂` count padded SHAKE256 blocks along the two key → message →
commitment chains. With five squeezes per matrix entry and one per challenge,
set `B = 5KL + 1`. The two matrices and challenges supply `2B` independent
squeezes. For unequal lengths, the longer message can use two of them
per saved call. In two-state units the pair therefore takes
`max(T₁, T₂, B + ceil((T₁ + T₂) / 2))` permutation calls. This meets both
the longest-chain and the two-lane work bounds under these assumptions.
For 32-byte messages that gives 99, 174 or 311 calls for two signatures in
ML-DSA-44, -65 or -87. `MlDsaSuite::verification_pair_savings` compares
this estimate with two optimized individual checks. This model counts
useful permutations in pairs and excludes duplicate lanes. Elapsed time
also depends on instruction throughput and worker availability. Rejection
sampling continues as needed in each lane.

For recurring signers, prepare each public key once and reuse it across
batches. Preparation fills the expanded matrix, transformed public vector and
public-key hash directly in one heap allocation. Its payload is 20,544
bytes for ML-DSA-44, 36,928 for ML-DSA-65 and 65,600 for ML-DSA-87.
The allocation holds only public values. Dropping the key frees it without
individually wiping the public coefficients. Polynomials owned by signing
and key generation retain their zeroization on drop.

On Arm SHA3, preparation overlaps the public-key hash with sampling matrix
entries directly into their final rows. For `R` padded public-key blocks and
five squeezes per entry, the `5KL + R` permutations take
`ceil((5KL + R) / 2)` calls. The totals are 45, 83 and 150 for ML-DSA-44,
-65 and -87. Only ML-DSA-65 has an unpaired final block. The test
`preparation_pairs_the_key_hash_with_matrix_squeezes` counts calls and
compares every matrix entry and the digest with independent SHAKE readers.

SoraNet admission-token verifiers share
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

For empty contexts, `MlDsaPreparedVerifyingKey::verify_pair` accepts two
keys of the same suite. On Arm SHA3 with `simd`, each lane starts with its
own stored public-key digest. Let `a` and `b` count padded message blocks
including that digest and the two prefix bytes. Let `c` count padded
commitment blocks. Assuming one squeeze per challenge, two separate
prepared verifications take `a + b + 2c` permutation calls, since each
can pair its challenge with the first message block. A paired verification
takes `max(a, b, 1 + ceil((a + b) / 2)) + c`. A gap of at least two
blocks lets both challenges advance the longer message. For two 32-byte
messages this reduces the count
from 16 to 9 for ML-DSA-44 and -65, and from 20 to 11 for ML-DSA-87.
Each lane still computes its own matrix product and verifies its challenge.

`iroha_crypto::pqc_verify_prepared_batch_deterministic` takes a slice of
borrowed prepared keys in message order. The caller chooses which keys to
retain. For 64 distinct signers the payloads total about 1.25, 2.25 or
4.00 MiB respectively. Use the encoded-key API for one-off signers.
Run `cargo bench -p iroha_crypto --bench signature_verification -- prepared`
to measure setup and cleanup, individual verification and batched verification
with 64 distinct prepared keys.

Run `cargo bench -p soranet_pq --bench mldsa_verify` to compare the previous
RustCrypto one-shot verifier with the streamed and prepared paths. It also
compares both implementations with a prepared key, measures preparation
plus drop separately, and times preparing a fresh key for each verification
against direct one-shot verification. Those results are medians of nine passes over 64
cases with 128-byte messages and a five-byte context. Additional one-shot
runs use 32-byte messages with an empty context and 4, 16, 32 and 64 KiB
messages with the five-byte context. The final comparisons measure the
optimized individual verifier (A) and paired verifier (B) with 64 distinct
keys and an empty context, first encoded and then prepared on both sides.
They cover equal lengths of 32 bytes and 64 KiB, plus a 64 KiB message
paired with 48 KiB or 32 bytes. Each reports the median of `1 − (B₁ + B₂)/(A₁ + A₂)`
over 41 alternating ABBA and BAAB quartets. These comparisons use per-thread
CPU time on Linux and macOS. The 32-byte wall-time measurements report
p50, p95, p99 and the number of calls strictly below 30 µs. The warmed corpus
uses 7,744 individual calls over 121 rotations of 64 encoded keys. The
separate ML-DSA-87 fresh-key run visits 4,096 distinct encoded keys once
per verifier in a permuted order. On Arm SHA3 with SIMD it compares
ordinary verification with helper limits from one through four. Key generation, signing and helper
construction happen before timing. Each call includes any scheduling delays.

For one signature at a time, construct a `MlDsa87Verifier` once and call
`verify(public_key, context, message, signature)` with the encoded inputs.
On Arm SHA3 with `simd`, `MlDsa87Verifier::new()?` starts four helpers.
Use `MlDsa87Verifier::with_helper_limit(n)?` to start up to `min(n, 4)`.
Zero uses ordinary verification without threads. The caller validates the
response and computes the transforms in a reusable buffer while helpers
expand the matrix. The message stays on the caller. This schedule covers
at most 69 combined context and message bytes. Other inputs and CPUs
use ordinary verification.

Helpers take row pairs in order of arrival, starting with rows 2–3,
then 4–5, 6–7 and finally 0–1. The caller counts these arrivals when the
transforms are ready and publishes the buffer without copying its 8 KiB
of coefficients. On Apple silicon each row starts with a group of five
columns. The last two columns are paired across rows. Other Arm SHA3
CPUs pair all seven columns across rows.

| Helpers admitted | Caller | Helpers |
|---:|---|---|
| 4 | Hash the public key and message | One row pair each |
| 3 | Assemble rows 0–1 | Each adds two columns of row 1 to its pair |
| 2 | Assemble rows 0–1, including the remaining two columns | Each adds two columns of row 1 and one of rows 6–7 |
| 1 | Assemble rows 0–1 and compute rows 4–5 | Compute rows 2–3, six columns of row 1 and rows 6–7 |
| 0 | Start the ordinary schedule | Late arrivals can supply rows 6–7 and then 4–5 |

With no initial arrivals, the caller checks for a complete suffix before
rows 4 and 6. The first late helper starts at the end of the matrix. It
can claim rows 4–5 if another helper has not already claimed them. The
caller closes those claims before row 4 and never waits for a suffix.
It uses only complete packed pairs and absorbs all nine commitment
blocks locally if it takes a suffix. Some matrix work can overlap.

With two or three helpers, the Apple silicon caller squeezes row 0
and column 6 of row 1 alongside the 20 hash blocks remaining through
`mu`. With one helper those blocks also advance four columns in each
of rows 4–5. Each of those rows ends with a triple. If rows 2–3 are still
missing, the caller computes rows 6–7 while the helper catches up.
The caller recomputes missing columns when assembling row 1.
After six rows, `mu` and the packed rows supply 832 bytes. If the last rows are pending,
the caller absorbs six complete 136-byte blocks, carrying the last 16
bytes forward. The final hash always covers the same ordered transcript.
Both helper and caller waits are bounded. The caller recomputes missing
results locally and checks the commitment.

Each worker can hold one active request and one queued request. Including
the caller, at most nine buffers can retain public verification data.
The caller reuses a buffer only after every worker has released it,
replaces its key and hints and resets all publications before dispatch.
No verification depends on an earlier key or result. Helpers briefly
poll between calls, sleep when idle and join on drop. This trades CPU
time for latency and can be slower under contention.
Ordinary `verify_mldsa` never starts helpers.
The [five-state measurements](benches/results/mldsa-five-87-m2-ultra.md)
compare both kernels and fresh-key calls under load with zero, one,
two and four helpers. The
[earlier four-helper comparison](benches/results/mldsa-fresh-87-m2-ultra.md)
also measures pool setup separately.

Run `cargo bench -p iroha_crypto --bench signature_verification -- batch`
to measure elapsed time. The distinct-key cases cover 2–2,048 signatures over
32-byte messages, a mix of 0–69 bytes, staggered lengths, 64 KiB messages and batches at
or above the parallel work limit. All encoded matrix expansions are timed.
With `rayon`, the parallel controls use one or two optimized individual
checks per job with the same eight-worker limit. For one short window,
`individual_balanced` also matches the batch job sizes and the choice of
schedule at two keys. The same-key cases include
preparation and cleanup. Key generation and signing precede the timer.

A window of fresh keys can contain up to 1,024 messages when each is
shorter than 70 bytes. Each message then needs a single SHAKE256 block
including the empty-context prefix and padding. For `w` workers, each
complete group of `2w` signatures yields `w` pairs. Of the remaining
`r` signatures, form `max(0, r − w)` pairs and leave the rest single.
Issue the pairs first. For equal-cost checks this keeps worker loads
within one signature and maximizes pairing under that constraint.
Other windows take the longest prefix of at most 128 signatures
and 8 MiB of messages. An oversized message runs alone. Parallel CPU work
normally starts at three fresh keys or 16 prepared keys. Inside an
installed multi-worker Rayon pool, two short fresh-key checks can use
`rayon::join` directly. Otherwise two keys share a single paired check.
The [small-batch CPU measurements](benches/results/mldsa-cpu-small-m2-ultra.md)
compare all three individual schedules with the same worker limit.

With the `rayon` feature, `verify_mldsa_batch_split` uses an installed
multi-worker Rayon pool with Arm SHA3 and `simd` when every message is
at most 69 bytes. This opt-in helper splits batches by signer. Each signer
has its own matrix and final commitment comparison. While one worker owns
both halves of a join, adjacent leaves can finish their commitments in two
SIMD lanes. Each leaf supplies its full Keccak state and its own padded
blocks. A second worker taking a key signals that the remaining checks can
finish independently. The flag changes only which worker finishes a hash.
Errors still follow input order, including when a later signature has a
malformed encoding. Other inputs and CPUs use individual checks on the
caller. No pool is created.

For a single signature the same helper instead partitions the output
rows of the equation. A worker borrows the transformed
response and challenge and computes complete rows through the inverse NTT,
hint and packing steps. The workers write disjoint slices in row order.
ML-DSA-44 uses two groups of two rows, ML-DSA-65 uses three groups of two
and ML-DSA-87 uses two groups of four. Keeping adjacent rows together lets
the sampler pair the last column when the column count is odd.

The measurements did not justify automatic selection in `iroha_crypto`.
Run `cargo bench --locked -p iroha_crypto --bench mldsa_cpu` to compare
the helper with whole-signature and row-parallel individual checks and
the default batch API. See the [matched CPU measurements](benches/results/mldsa-cpu-streams-m2-ultra.md)
and the [earlier row projection trial](benches/results/mldsa-cpu-rows-m2-ultra.md).

The [extra-signature experiment](benches/results/mldsa-cpu-fractional-m2-ultra.md)
tests three to five different keys on two to four CPU workers. Each worker
checks a whole key and part of the last key's matrix. Splitting by rows or
columns increased elapsed time on the measured host. Both variants remain
test-only.

On Apple silicon macOS, `iroha_crypto/mldsa-metal` (included in the daemon's
`accel-metal` feature) enables a separate schedule for large short-message
windows. Each key has an independent SHAKE128 matrix. The GPU can expand
these matrices concurrently with sampling the challenges and hashing
each key and message. A group of 128 threads transforms each polynomial,
then one group per row computes the dot product, subtracts the public-key
correction, inverts the transform and packs the hinted high bits. The host
compares every recomputed commitment with its original signature.

The minimum GPU window sizes are 1,024, 768 and 512 for ML-DSA-44, -65
and -87 respectively. One process-wide workspace holds at most 1,024
signatures and 87,292,936 bytes of Metal buffers. First use compiles
the kernels. Busy or unavailable hardware, incomplete rejection sampling
or a failed check leaves the unverified suffix for the CPU. No verification
result or expanded key is reused. See the [short-message measurements](benches/results/mldsa-short-m2-ultra.md)
for controls and hardware costs.

For the remaining mixed lengths the scheduler sorts indices by descending message length
and maximizes estimated permutation savings in linear time after sorting.
It tracks the parity of padded block counts because two excess blocks can
share two independent squeezes, saving one call. One unmatched block
cannot do that. Only indices move, so each signature stays bound to its
own key and message. The scheduler tests compare the total savings to an
exhaustive search over all pairings of small batches.

See the [batch window measurements](benches/results/mldsa-window-m2-ultra.md)
for comparisons against optimized individual verification on one worker
and at equal worker limits. The [transform measurements](benches/results/mldsa-distinct-batch-m2-ultra.md)
cover the previous schedule and the cost of preparing distinct keys.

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

### Public-key hashing and matrix expansion on the M3 Max

SHAKE128 and SHAKE256 use the same 24-round Keccak-f[1600] permutation.
The Arm kernel evaluates `(P(s), P(t))` in a single call even when the two
states have different rates. In this earlier experiment, the 64-key benchmark corpus required five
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

### Scheduling commitment hashing in the row-pair benchmark

For two matrix polynomials requiring five squeezes each, let `h ≤ 10` be
the number of ready SHAKE256 blocks. Pairing `⌊h/2⌋` blocks with one
polynomial and `⌈h/2⌉` with the other gives `5 + ⌈h/2⌉` kernel calls
instead of `5 + h`. The hash blocks stay in input order. While hashing
the commitment, this benchmark carried an odd block into the next row pair.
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

### One-shot permutation bound in two-state units

The Arm SHA3 verifier processes the public key, message representative
and commitment in order. At each SHAKE256 boundary it retains the
64-byte digest (`tr` or `mu`) and clears every other lane. The next
input has 64 zero bytes in that position, so XOR leaves the digest in
place. Complete message blocks are borrowed. The prefix and padding
need at most four blocks of scratch, independent of message length.

Each matrix pair can supply ten partners for those dependent hash
blocks, five per entry. The verifier schedules the largest available
even number up to ten. It can pack rows independently of `mu`, so a
lone message block may wait for the final row. On ML-DSA-87 with a
128-byte message and five-byte context, this block and seven available
commitment blocks use four partners from each of two matrix streams.
The padded commitment suffix is absorbed directly from the row buffer.

For one signature, assume five squeezes per matrix entry and one
challenge squeeze. Let `T` count all padded blocks on the sequential
key → message → commitment path. Total useful single-state permutations
are `U = 5KL + T + 1`, including the challenge. Until the last row is
available, at most `floor((64 + (K − 1) × packed_row_bytes) / 136)`
commitment blocks are ready. If `S` blocks remain, the last `S` calls
must be sequential. The two-state lower bound is therefore
`max(T, S + ceil((U − S) / 2))`.

For the two-state model, convert useful work before the last `S` calls
to pairs, with a single for an odd remainder. Discard duplicate lanes
and perform the conversion separately for each verification.
The challenge shares a call with the first key block. In the general
schedule, before the final row, each expansion either uses
every partner or leaves at most one key or message block pending.
The final row supplies at least 20 partners, while at most seven
commitment blocks are ready. If earlier partners went unused, the
final row therefore has room for the entire remaining even prefix.
If all earlier partners were used, the last row simply takes as many
more as fit. Thus `X = min(5KL, 2 × floor((T − 1 − S) / 2))`
matrix squeezes overlap the chain. The remaining squeezes pair with
each other, giving `T + (5KL − X) / 2` calls, equal to the bound.

| Suite, 128-byte message and five-byte context | U | S | Paired calls | Single calls | Total and bound |
| --- | ---: | ---: | ---: | ---: | ---: |
| ML-DSA-44 | 100 | 3 | 48 | 4 | 52 |
| ML-DSA-65 | 175 | 2 | 86 | 3 | 89 |
| ML-DSA-87 | 312 | 2 | 155 | 2 | 157 |

For ML-DSA-87 inputs of 70–1,973 combined bytes the eight reserved entries provide 40
partners. After the first key block, up to 34 key and message blocks
and seven early commitment blocks can use these partners. Rounding 41
down to an even number gives 40. At 1,974 combined bytes there are
42 blocks, so the verifier switches to the general schedule.

On Apple silicon macOS with SHA3, ML-DSA-87 with 0–69 combined bytes
uses 62 five-state calls and two singles for an ordinary one-shot check.
The 56 matrix entries account for 280 permutations. The public key,
challenge, message and commitment add 20, 1, 1 and 9, giving 311.
With whole-row packing, at most seven complete commitment blocks are
ready before the final row. The eighth depends on that row and the
padding block depends on the eighth. At width five the schedule attains
`ceil((311 − 2) / 5) + 2 = 64` calls, executing 312 permutations including
the duplicate. At width three the corresponding minimum is 105 calls.
These bounds count kernel invocations under the squeeze and packing
assumptions above. Elapsed time depends on the cost of each invocation.
At 70 bytes the schedule uses 80 triples, 35 pairs and two singles,
or 117 calls.
Both schedules take 157 calls in the two-state model.

The sequential chain determines the bound once `T − S ≥ 5KL + 1`.
Let `R` count padded key blocks and `E` count the complete commitment
blocks available before the last row. For a context of `C` bytes and a
message of `n` bytes, `T − S = R + floor((66 + C + n) / 136) + 1 + E`.
The first such message length is `136 × (5KL − R − E) − 66 − C`.
With the five-byte context above, this is 8,905 bytes for ML-DSA-44,
17,609 for ML-DSA-65 and 34,337 for ML-DSA-87. Beyond that point every
additional message block costs one more call.

`one_shot_reaches_the_bound_in_two_state_units` checks actual kernel
widths on Arm SHA3 and the normalized totals, including lengths where
`T` starts to dominate. Longer rejection streams can require additional squeezes.
The bound concerns permutation calls. Wall time also depends on
sampling, transforms, packing and the CPU.

### Arm SHA3 permutation

`mldsa_keccak_neon.rs` uses Rust intrinsics for the full 24 rounds of
Keccak-f[1600]. Each vector carries one word from each of two independent
states. For a sequential tail, only the low lane carries input and the
kernel writes back only that result. The round computes column
parities with two three-input XORs per column, combines the column
correction with each rotation, and starts the nonlinear row step as soon
as its three inputs are available. A runtime SHA3 check guards the kernel.
The portable path uses the `keccak` crate. Tests compare both widths with
independent permutations on walking bits, dense inputs and constant states.

In earlier experiments on a shared M3 Max, a six-round
register-renaming kernel removed 160 instructions from the 24-round loop
but increased median verification latency in every tested suite and message
length. A second experiment kept two matrix states in registers across five
consecutive squeezes. It increased latency for ML-DSA-44 at all three
message lengths and showed mixed results for ML-DSA-65 and -87.
[Paired timings, stack measurements and profiles](benches/results/mldsa-distinct-shared-m3-max.md)

### Reading the challenge sampler in SHAKE256 blocks

The FIPS 204 `SampleInBall` implementation reads one 136-byte SHAKE256 rate
block, takes the first eight bytes for signs, then consumes rejection samples
in order. It rotates the sign word once so the current coefficient
index selects the next sign modulo 64. A rejected index exceeds the
current index, so both slots are still zero. Writing zeros preserves
the polynomial and the sign position. The sampler refills on demand.
The unit tests compare against a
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
