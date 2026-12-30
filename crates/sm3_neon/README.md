# SM3 NEON helper

`iroha_crypto` uses this crate for SM3 hashing on AArch64 with the
`sm-neon` feature. The safe `digest(message)` entry point checks NEON support
and returns `Option<[u8; 32]>`. An unsupported target returns `None` so the
caller can use RustCrypto. The optional `force-neon` feature assumes NEON on
AArch64 for benchmarks and tests on known hardware.

## Compression and storage

The digest reads full 64-byte blocks directly from the caller's slice and uses
one 64-byte stack buffer for final padding. A single compression loop processes
the full blocks and the padding so the compiler can keep the chaining state in
registers between blocks. Hashing uses no heap allocations.

Four NEON vectors hold the previous 16 schedule words. Each expansion produces
four new words. The fourth word depends on the first, and the linearity of the
SM3 permutation `P1` lets the implementation add that contribution after the
other lanes have been computed. The correction stays in the last vector lane.
Each group of four rounds consumes
`W[j] XOR W[j+4]` directly. The 32-byte digest follows the standard SM3
compression function and padding rules. The round loop rotates one 32-bit
constant by four bits per group and switches to the second SM3 constant at
round 16. [SM3 algorithm description](https://datatracker.ietf.org/doc/html/draft-sca-cfrg-sm3-02#section-5)

Rolling schedule storage also appears in recent work on SM3 register
utilization. That study measures independent messages on GPUs. This helper
operates on a single message on the CPU. [Dong et al., HI-SM3 (2025), §3.3](https://doi.org/10.1007/s11390-025-4285-7)

## Building and testing

```sh
cargo test -p sm3-neon
cargo bench -p sm3-neon --bench digest
cargo test -p iroha_crypto --features "sm sm-neon sm-neon-force" \
    sm::sm_accel::tests::neon_sm3_digest_matches_scalar_under_force
```

The tests compare digests with published vectors and RustCrypto, including
every padding offset and single-bit input blocks. The benchmarks compare NEON
with RustCrypto for 32-byte, 1 KiB, and 1 MiB messages.

## License

Apache License, Version 2.0 (see the workspace `LICENSE` file).
