# Aigis-Sig2 with SM3

The crate implements deterministic key derivation, signing and verification for PQMagic's Aigis-Sig parameter set 2 in safe Rust. The reference is the Apache-2.0 PQMagic standard implementation at revision `48e86077c72d0e36a57f9578064f7471b64622ad`. The upstream scheme and its separate Aigis-Sig+ submission have distinct parameters and encodings. [PQMagic reference](https://github.com/pqcrypto-cn/PQMagic/tree/48e86077c72d0e36a57f9578064f7471b64622ad/sig/aigis-sig/std)

Iroha stores a 32-byte key-generation seed. Public keys occupy 1,312 bytes and detached signatures occupy 2,445 bytes. Signing uses the upstream empty context, with `00 00` preceding the message in the signing transcript. The verifier checks the rounded public coefficients, a nonzero public polynomial vector, response norms, sorted hints, zero padding, challenge weight and sign padding. SM3 expansion hashes a four-byte big-endian counter followed by the input for each digest block. RustCrypto provides the portable digest. The `simd` feature uses the workspace SM3 NEON implementation for short inputs on supported AArch64 machines. [Upstream expansion](https://github.com/pqcrypto-cn/PQMagic/blob/48e86077c72d0e36a57f9578064f7471b64622ad/hash/sm3/sm3_extended.c)

Verification computes each row of `A·z − c·(2^D t₁)` in the number-theoretic transform (NTT) domain. By linearity, one inverse NTT per row recovers the coefficients for hint processing. This takes five inverse transforms per signature.

The implementation enforces PQMagic's published buffer sizes and conditional second-page rules. If rejection sampling exhausts the available bytes, verification rejects the input and key generation or signing reports failure. Signing also reports exhaustion of its 16-bit mask nonce space.

## Interoperability

The two `sm3-2-*.bin` fixtures contain the upstream key-generation seed, five-byte context, 59-byte message, public key and detached signature for cases 0 and 1. The order matches these fields in the published file, with hexadecimal text decoded to bytes and the expanded secret omitted. Tests check each complete public key and signature byte for byte. [Published SM3 mode 2 vectors](https://github.com/pqcrypto-cn/PQMagic/blob/48e86077c72d0e36a57f9578064f7471b64622ad/test_vectors/aigis-sig/sm3-2.txt)

The `empty-context.bin` fixture contains the public key followed by the detached signature produced by the pinned C implementation. To reproduce it, call `pqmagic_aigis_sig2_std_keypair_internal` with the 32 seed bytes from `00` through `1f`, then `pqmagic_aigis_sig2_std_signature` on the ASCII message `Iroha Aigis-Sig2 SM3` with a zero-length context.
