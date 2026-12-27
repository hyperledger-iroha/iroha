SM4 NEON Helper
================

This crate hosts the ARMv8 NEON acceleration glue for the SM4 block cipher that
`iroha_crypto` dispatches to behind the `sm-neon` feature. It is currently a
workspace‑only helper and is not published to crates.io.

Overview
--------

- Targets `aarch64` NEON and exposes a tiny safe API:
  - `is_supported()` detects NEON at runtime via `is_aarch64_feature_detected!`
    (or always returns `true` when the optional `force-neon` feature is enabled
    for benchmarking/CI use on known hardware).
  - `encrypt_block` / `decrypt_block` wrap the accelerated core and return
    `Option<[u8; 16]>`, yielding `None` when NEON is unavailable so callers can
    fall back to the scalar RustCrypto implementation.
- Encryption generates each round key from the four preceding words and
  consumes it immediately. Decryption expands the 32 keys once and consumes
  them in reverse order. The key schedule generates CK by advancing its
  four packed bytes by 28 independently, modulo 256.
- The block rounds keep their state in NEON registers. Four independent
  `TBL` lookups each cover 64 bytes of the published S-box. Exactly one
  quarter contains each byte index, and out-of-range lookups yield zero,
  so XOR combines the four results. The scalar key schedule uses the same S-box.
- For GCM records of at most 32 bytes, one set of four lanes encrypts the
  zero block, the tag counter and the first two payload counters. The short
  path generates its round keys as it goes.
- For CCM records of at most 32 bytes, the four lanes encrypt the first CBC-MAC
  block B0, the tag counter A0 and the payload counters A1 and A2. The CBC-MAC
  of the associated data and plaintext continues from the encrypted B0.
- For GCM and CCM, each NEON lane encrypts a different counter. Two sets of four
  counters use the same round key. A single pair consumes keys as they are
  generated. Multiple pairs reuse a 128-byte expanded schedule, which is
  zeroized after the pairs. A final group of four counters
  consumes its round keys as they are generated. The caller
  advances the portable counter by the number of blocks consumed to process
  the tail. Each group uses the same 96-bit prefix. A request that crosses
  the low 32-bit counter boundary leaves the buffer untouched for the caller.
- A scalar parity test runs when the crate is compiled for `aarch64` to ensure
  deterministic behaviour against the crate's own portable GM/T 0002‑2012
  reference rounds.

Safety
------

- All NEON intrinsics live in `unsafe` blocks. The public API only uses `unsafe`
  internally and guarantees:
  - Inputs are borrowed slices, so callers never construct invalid NEON vectors.
  - The accelerated functions are only invoked when `is_supported()` is true,
    preventing illegal instruction traps.
- Any future changes to the NEON implementation must retain the scalar fallback
  for determinism across heterogeneous consensus nodes. When the `force-neon`
  feature is used, callers must ensure they run on NEON-capable hardware.

Building & Testing
------------------

```
cargo check -p sm4-neon
cargo test -p sm4-neon
cargo bench -p iroha_crypto --bench sm_perf -- sm4_block
cargo test  -p iroha_crypto --features "sm sm-neon" \
    sm::sm_accel::tests::neon_force_disable_disables_accel
# Optional: exercise the forced feature flag in auto mode
cargo test  -p iroha_crypto --features "sm sm-neon sm-neon-force" \
    sm::sm_accel::tests::neon_force_feature_enables_accel
```

The dedicated crate tests only run on `aarch64`; the cross‑crate test verifies
that the runtime disable guard falls back to the scalar path, including when the
forced feature is compiled and an explicit disable policy is active.

License
-------

Apache License, Version 2.0 (see the workspace `LICENSE` file).
