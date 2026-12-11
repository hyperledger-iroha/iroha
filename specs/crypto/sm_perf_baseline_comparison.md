### SM implementation comparison on Apple M3 Max

Local release-mode measurements on macOS arm64 used rustc 1.99.1. The timing
harness alternated the old and new implementations and recorded thread CPU
time to reduce noise from concurrent builds. The SM2 and SM4 rows use medians
of 19 samples and SM3 uses nine. The SM2 row divides the time for 64 distinct
public scalar pairs by 64. The SM4 rows use a 16-byte AAD and a 1 KiB payload.

| Operation | Before | After |
| --- | ---: | ---: |
| SM2 verification double-scalar multiplication | 164.8 µs | 140.4 µs |
| SM3 NEON digest, 32 B | 298 ns | 190 ns |
| SM3 NEON digest, 1 MiB | 4.50 ms | 2.76 ms |
| SM4-GCM encrypt | 15.65 µs | 13.56 µs |
| SM4-GCM decrypt | 15.78 µs | 13.64 µs |
| SM4-CCM encrypt | 32.05 µs | 29.86 µs |
| SM4-CCM decrypt | 32.11 µs | 31.05 µs |

For 1 KiB, the counted Rust heap requests for GCM encryption fell from eight
allocations totaling 5,184 bytes to one 1,024-byte allocation. Decryption
fell from eight totaling 4,192 bytes to one 1,024-byte allocation. The
1 MiB NEON hash eliminated its 1,048,640-byte padded message allocation.
In two otherwise identical executables calling only CCM encrypt and decrypt
with runtime lengths, Mach-O `__text` measured 296,316 bytes before and
218,044 bytes after. Each figure includes the executable's Rust runtime.
Protocol digest, signature, ciphertext and tag sizes are identical between
the two implementations.

For public-entry-point comparisons, run `cargo bench -p iroha_crypto --bench
sm_perf` on both revisions. `cargo bench -p sm3-neon --bench digest` covers
the three NEON message sizes. These Criterion runs report wall time.
On this host during concurrent builds, the wall-time comparison for SM2
verification and SM4-GCM encrypt/decrypt was inconclusive (Criterion
`p = 0.21`, `0.06` and `0.82`, respectively).
To check the SM2, SM3 and portable GCM allocation counts through the public
API, run `cargo test -p iroha_crypto --test public_key_allocation_custody sm`.

The NEON schedule applies a rolling register window to one CPU message.
Dong and coauthors study schedule storage for parallel GPU hashes.
[HI-SM3 (2025)](https://doi.org/10.1007/s11390-025-4285-7)

For GCM, RustCrypto's GHASH supplies the field multiplication over GF(2¹²⁸).
Tarsha Kurdi and Möller compare multiplication strategies on CPUs with and
without carry-less multiply instructions. [GHASH and POLYVAL study](https://eprint.iacr.org/2025/2171)

### SM4 single-block round functions on Apple M3 Max

Against `641d7834af`, median thread CPU time per raw 16-byte block fell from
553 to 228 ns for encryption and from 630 to 440 ns for decryption. These
operations include key expansion. The M3 Max comparison used rustc 1.99.1
at `opt-level=3`, alternating both implementations across 31 samples. Each
sample cycled through 256 distinct key/block pairs 16 times. The public
Criterion cases are `sm4_block/encrypt` and `sm4_block/decrypt`.

In the standalone ARM64 Mach-O object for `sm4-neon`, the machine-code
section shrank from 2,060 to 1,124 bytes, and the 272-byte writable table
cache disappeared. The total section size including alignment fell from
3,384 to 2,232 bytes. Encryption consumes each key as it is generated.
Decryption reads the expanded schedule in reverse.

### SM2 compact-key parsing and identity hashing on Apple M3 Max

| Operation | Before | After |
| --- | ---: | ---: |
| Parse a compact key with the standard 16-byte identifier | 955 ns | 254 ns |
| Parse a compact key with a different 16-byte identifier | 955 ns | 254 ns |
| Parse a compact key with an 8,191-byte identifier | 22.33 µs | 444 ns |
| Compute ZA for the standard identifier | 701 ns | 375 ns |

The baseline uses the parser in `e21f7d4e3b`. These are median thread CPU
times across 20 alternating pairs, using rustc 1.99.1 at `opt-level=3`. Each
side parsed the same prebuilt envelope 8,192 times per sample (512 for the
maximum identifier). The parse rows time `BorrowedKey::parse` and consume
its result. The public constructor, which also stores the key, has separate
Criterion cases under `sm2_identity/parse_compact`.

The temporary parsed key shrank from 120 to 104 bytes on this target. A single
112-byte process-wide slot stores the standard-identifier SM3 prefix. Each
verification still hashes its own key coordinates. The paired median ratio
for parsing plus verifying a valid signature was 1.003×, within measurement
noise.

### SM4-GCM bulk counters, SM3 constants and SM2 DER on Apple M3 Max

These measurements compare against `41f0cf212d` on macOS arm64 with rustc
1.99.1 at `opt-level=3`. GCM and DER use median thread CPU times from 19
alternating before/after samples. GCM measures the Rust encryption and
authenticated decryption functions with a 12-byte nonce and 16-byte AAD.
Each nonempty message made one heap allocation for the returned payload.

| SM4-GCM operation | Before | After |
| --- | ---: | ---: |
| Encrypt 64 bytes | 1.53 µs | 1.10 µs |
| Encrypt 1 KiB | 13.54 µs | 3.20 µs |
| Decrypt 1 KiB | 13.57 µs | 3.20 µs |
| Encrypt 64 KiB | 820.63 µs | 149.23 µs |
| Decrypt 64 KiB | 843.10 µs | 149.47 µs |

Each NEON lane processes a separate 32-bit counter. Interleaving two independent
groups of four lets the processor overlap their round dependencies. The helper
uses a zeroizing 128-byte round-key schedule per bulk call. Its ARM64 Mach-O
machine-code section grew from 1,124 to 2,704 bytes. Raw single-block
encryption took 229 ns in both versions. Run `cargo bench -p iroha_crypto
--bench sm_perf -- sm4_gcm_sizes` to measure the public API at six sizes
from 63 bytes to 64 KiB. The four-lane word layout follows the
parallel SM4 construction described in [Guo, §2](https://eprint.iacr.org/2022/1154).

The SM3 helper replaced a 256-byte table with rotations of the two standard
round constants. Its standalone ARM64 object footprint including alignment
fell from 1,752 to 1,536 bytes. In 41 alternating pairs, the median time for
a 32-byte input fell from 166.6 to 160.2 ns. The paired ratios for 1 KiB and
1 MiB were within 0.2% of parity.

SM2 DER export now writes both scalar magnitudes into one exactly sized
allocation. For two full-width integers requiring sign padding, the 72-byte
result took 33 ns and one 72-byte allocation, down from 128 ns and five
allocations totaling 264 bytes. For two full-width integers needing no sign
padding, the 70-byte result went from 68 to 33 ns and from three allocations
to one. The public Criterion case is `sm2_signature_der`.

### SM2 key generation and signing on Apple M3 Max

The baseline is `ec2a8a5048`. The two macOS arm64 release binaries used rustc
1.99.1, 16 codegen units, LTO off, and `iroha_crypto` with features `sm,rand`
and defaults disabled. Each of 25 pairs ran the binaries in alternating order.
The first row times the first seeded key pair in each fresh process. Warm
rows time 48 calls per sample. Times are separate thread CPU medians and
speedups are medians of the paired ratios. The same synthetic seeds and
messages produced identical public-key and deterministic signature bytes.

| Public API operation | Before | After | Paired speedup | Heap allocations per call, before → after |
| --- | ---: | ---: | ---: | ---: |
| First seeded pair | 401 µs | 307 µs | 1.30× | 15 → 5 |
| Warm seeded pair | 400 µs | 79.7 µs | 4.69× | 14 → 4 |
| Derive compact public key | 185 µs | 77.4 µs | 2.38× | 4 → 1 |
| Derive owned verifying key | 184 µs | 78.2 µs | 2.35× | 2 → 1 |
| Deterministic sign, 48 bytes | 372 µs | 180 µs | 2.16× | 1 → 1 |

For the standard 16-byte identifier, warm seeded generation requested 364
heap bytes per call, down from 942. Compact derivation requested only the
84 bytes retained by the public key, down from 199. The typed private key
shrank from 56 to 48 inline bytes and shares the standard identifier. A
custom identifier retains its exact UTF-8 bytes in an owned slice.

The constant-time fixed-generator table adds 25,352 bytes of writable static
data to the measured arm64 executable. The first fixed-base operation
initializes it, accounting for the difference between the cold and warm
operations. Iroha's verification-only path continues to use its public
two-scalar multiplication. The Criterion group `sm2_key_derivation` covers
seeded generation and compact derivation, and `sm2_vs_ed25519_sign/sm2_sign`
covers signing.

Fixed-base precomputation also appears in Huang, Zhong and Xiao's 2026
SM2 hardware study. The software figures above measure RustCrypto's
signed radix-16 table on this host.
[Hardware study](https://doi.org/10.3390/electronics15173866),
[RustCrypto SM2 feature](https://docs.rs/crate/sm2/0.14.0/features#precomputed-tables).

### SM4-CCM counter groups on Apple M3 Max

On AArch64 the SM4-CCM counter phase uses the four-lane NEON kernel shared
with GCM. Each block keeps CCM's A1 origin and nonce bits, including the
nonce bytes in the low word for 12- and 13-byte nonces. CBC-MAC consumes
the original plaintext in order. The per-message header shrank from 48 to
16 bytes on this target by retaining only B0, which also encodes the tag
width and all information needed to derive A0.
[NIST SP 800-38C](https://csrc.nist.gov/pubs/sp/800/38/c/upd1/final)

Against `ec2a8a5048`, the median paired speedups for 1 KiB with a 12-byte
nonce were 1.60× for both seal and open. At 64 KiB with an 8-byte nonce,
both operations were 1.65× faster. The 32-byte case with a 13-byte nonce
stayed within 1% of parity. The harness used 31 alternating thread-CPU-time
pairs with rustc 1.99.1 at `opt-level=3`, a 16-byte tag and 16 bytes of AAD.
The public Criterion group `sm4_ccm` covers 63 bytes through 64 KiB.

### SM2 parsing and key export on Apple M3 Max

The baseline is `bbd87a35f3`. Two arm64 release binaries used rustc 1.99.1,
16 codegen units, LTO off, and the `sm,rand` features with defaults disabled.
Each of 25 samples ran the binaries in alternating order. Times are median
thread CPU time per call and speedups are median paired ratios. The allocator
counted calls on each public API. The prefixed text and PEM outputs matched
byte for byte. The `sm2_key_export` Criterion group exercises both identifier
lengths and public DER and PEM export.

| Operation | Before | After | Paired speedup | Heap allocations per call |
| --- | ---: | ---: | ---: | ---: |
| Parse compact key, 16-byte ID | 446 ns | 356 ns | 1.25× | 1 → 1 |
| Parse compact key, 8,191-byte ID | 805 ns | 687 ns | 1.16× | 1 → 1 |
| Format prefixed text, 16-byte ID | 414 ns | 209 ns | 2.01× | 3 → 1 |
| Format prefixed text, 8,191-byte ID | 23.54 µs | 4.44 µs | 5.53× | 3 → 1 |
| Export public DER | 466 ns | 266 ns | 1.74× | 2 → 1 |
| Export public PEM | 777 ns | 475 ns | 1.65× | 8 → 2 |
| Import public PEM | 2.65 µs | 2.19 µs | 1.21× | 2 → 2 |
| Export private PEM | 71.16 µs | 77.52 µs | 0.95× | 10 → 3 |

Compact parsing stores one borrow of the validated envelope. The parsed
key occupies 88 bytes on this target, down from 104. SEC1 decoding checks
the field bounds and curve equation. The fixed tag identifies the original
canonical coordinates for hashing. Prefixed export reads the ID and point
directly into the final string. With the standard ID the allocator requested
176 bytes, down from 324. With the maximum ID it requested 16,528 bytes,
down from 24,851. Public DER reuses its encoded buffer. PEM export uses
the PKCS#8/SPKI encoder with LF line endings and 64-character Base64 lines.
Private PEM export requested 488 bytes, down from 1,290. Its paired speed
ratio had an interquartile range of 0.86–1.02, spanning parity.

A separate trial shared the eight odd generator multiples in a 776-byte
slot. The paired interquartile ranges for full signature verification
included parity on both owned and compact keys. Production retains the
existing interleaved multiplication.

### SM4 NEON S-box and short counter groups on Apple M3 Max

The baseline is `bbd87a35f3`. These are thread CPU times for the SM4 NEON
helper, built with rustc 1.99.1 at `opt-level=3` on macOS arm64. Times are
independent medians and speedups are medians of 31 alternating paired samples.
Each counter call includes the key schedule and in-place XOR.

| Operation | Before | After | Paired speedup |
| --- | ---: | ---: | ---: |
| Single-block encrypt | 252.5 ns | 238.8 ns | 1.06× |
| Single-block decrypt | 440.9 ns | 417.0 ns | 1.06× |
| Four counters, 64 bytes | 394.9 ns | 236.0 ns | 1.64× |
| Eight counters, 128 bytes | 448.7 ns | 436.9 ns | 1.04× |
| 1 KiB of counters | 2.53 µs | 2.40 µs | 1.06× |
| 64 KiB of counters | 151 µs | 142 µs | 1.06× |

The four table lookups can execute independently because their 64-byte
domains are disjoint. A single four-counter group streams the keys through
its round loop and needs no materialized 128-byte schedule. The key schedule
computes each CK word with four parallel byte additions as specified in
[the SM4 key schedule](https://datatracker.ietf.org/doc/html/draft-ribose-cfrg-sm4-10#section-7.3.2).

A separate comparison of the complete Rust GCM operations used 15 alternating
pairs, 16-byte AAD and a 16-byte tag. At 64 bytes, seal and open were 1.12× and
1.19× faster. At 64 KiB, both were 1.054× faster. The 128- and 192-byte seals
were 1.4% and 1.2% slower. CCM seal gained 1.07× at 64 bytes and was within
1% of parity at 64 KiB.

The standalone arm64 Mach-O helper object shrank from 4,272 to 3,776 section
bytes including alignment, with embedded LLVM bitcode disabled. A stripped
executable that calls all three operations had 384 fewer bytes in
`__TEXT,__const` and 192 more in `__TEXT,__text`. Segment alignment kept its
file length at 342,224 bytes in both builds.

### SM Performance Snapshot (Apple Silicon)

Benchmarks compare scalar, runtime auto-detection, and forced NEON runs (medians, µs).

| Benchmark | Scalar | Auto | Neon-Force | Auto vs Scalar | Neon vs Scalar | Neon vs Auto |
|-----------|--------|------|------------|----------------|---------------|--------------|
| sm2_vs_ed25519_sign/ed25519_sign |    32.83 |  32.91 |      32.82 |      +0.23% |       -0.03% |      -0.25% |
| sm2_vs_ed25519_sign/sm2_sign |   302.19 | 301.51 |     301.98 |      -0.23% |       -0.07% |      +0.16% |
| sm2_vs_ed25519_verify/verify/ed25519 |    35.43 |  35.80 |      35.47 |      +1.04% |       +0.12% |      -0.91% |
| sm2_vs_ed25519_verify/verify/sm2 |   270.66 | 269.30 |     269.28 |      -0.50% |       -0.51% |      -0.01% |
| sm3_vs_sha256_hash/sha256_hash |    11.59 |  11.61 |      11.62 |      +0.18% |       +0.24% |      +0.06% |
| sm3_vs_sha256_hash/sm3_hash |    11.34 |  57.95 |      57.94 |    +410.90% |     +410.86% |      -0.01% |
| sm4_vs_chacha20poly1305_decrypt/chacha20poly1305_decrypt |     1.89 |   1.89 |       1.90 |      -0.04% |       +0.47% |      +0.51% |
| sm4_vs_chacha20poly1305_decrypt/sm4_gcm_decrypt |    16.02 |  16.05 |      16.06 |      +0.20% |       +0.30% |      +0.10% |
| sm4_vs_chacha20poly1305_encrypt/chacha20poly1305_encrypt |     1.83 |   1.82 |       1.82 |      -0.17% |       -0.18% |      -0.01% |
| sm4_vs_chacha20poly1305_encrypt/sm4_gcm_encrypt |    15.97 |  15.96 |      15.94 |      -0.01% |       -0.16% |      -0.14% |

Metadata: scalar={'cpu': 'm3-pro-local', 'target_arch': 'aarch64', 'target_os': 'macos'}, auto={'cpu': 'm3-pro-local', 'target_arch': 'aarch64', 'target_os': 'macos'}, neon-force={'cpu': 'm3-pro-local', 'target_arch': 'aarch64', 'target_os': 'macos'}.

### SM Performance Snapshot (x86_64 Rosetta, Apple M3 Pro)

Benchmarks compare scalar, runtime auto-detection, and forced NEON runs (medians, µs) captured under Rosetta.

| Benchmark | Scalar | Auto | Neon-Force | Auto vs Scalar | Neon vs Scalar | Neon vs Auto |
|-----------|--------|------|------------|----------------|---------------|--------------|
| sm2_vs_ed25519_sign/ed25519_sign |    57.43 |  57.12 |      55.77 |          -0.53% |         -2.88% |        -2.36% |
| sm2_vs_ed25519_sign/sm2_sign |   572.76 | 568.71 |     557.83 |          -0.71% |         -2.61% |        -1.91% |
| sm2_vs_ed25519_verify/verify/ed25519 |    69.03 |  68.42 |      66.28 |          -0.88% |         -3.97% |        -3.12% |
| sm2_vs_ed25519_verify/verify/sm2 |   521.73 | 514.50 |     502.17 |          -1.38% |         -3.75% |        -2.40% |
| sm3_vs_sha256_hash/sha256_hash |    16.78 |  16.58 |      16.16 |          -1.19% |         -3.69% |        -2.52% |
| sm3_vs_sha256_hash/sm3_hash |    15.78 |  15.51 |      15.04 |          -1.71% |         -4.69% |        -3.03% |
| sm4_vs_chacha20poly1305_decrypt/chacha20poly1305_decrypt |     1.96 |   1.97 |       1.97 |           0.39% |          0.16% |        -0.23% |
| sm4_vs_chacha20poly1305_decrypt/sm4_gcm_decrypt |    16.26 |  16.38 |      16.26 |           0.72% |         -0.01% |        -0.72% |
| sm4_vs_chacha20poly1305_encrypt/chacha20poly1305_encrypt |     1.96 |   2.00 |       1.93 |           2.23% |         -1.14% |        -3.30% |
| sm4_vs_chacha20poly1305_encrypt/sm4_gcm_encrypt |    16.60 |  16.58 |      16.15 |          -0.10% |         -2.66% |        -2.57% |

Metadata: scalar={'cpu': 'm3-pro-rosetta', 'target_arch': 'x86_64', 'target_os': 'macos'}, auto={'cpu': 'm3-pro-rosetta', 'target_arch': 'x86_64', 'target_os': 'macos'}, neon-force={'cpu': 'm3-pro-rosetta', 'target_arch': 'x86_64', 'target_os': 'macos'}.
